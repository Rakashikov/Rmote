//! How a server is: its system, its load, and what somebody should look after. One script tells it
//! at the sign-in. It only reads, and what the server does not know stays unknown.

use std::{
    collections::{BTreeSet, HashMap},
    str::FromStr,
    sync::Arc,
    time::{Duration, SystemTime},
};

use russh::ChannelMsg;
use serde::{Deserialize, Serialize};
use tokio::time::timeout;

use crate::{errand::Errand, remote_path::is_trick, session::Server};

const SCRIPT: &str = include_str!("health.sh");
/// Nobody waits longer for it. What has come by then counts.
const PATIENCE: Duration = Duration::from_millis(2500);
/// More is not read.
const SAID: usize = 512 * 1024;
/// So many of the busiest programs are told.
const PROGRAMS: usize = 3;
const DAY: i64 = 24 * 60 * 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Room {
    pub used: u64,
    pub total: u64,
}

impl Room {
    /// Like `df`: rounded up, so that only a really full one has 100.
    pub fn percent(self) -> u64 {
        let used = self.used.saturating_mul(100);
        used.div_ceil(self.total.max(1)).min(100)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Disk {
    pub place: String,
    pub room: Room,
}

/// Something that somebody should look after.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Need {
    /// Not only soon, but now.
    pub is_urgent: bool,
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Health {
    pub system: Option<String>,
    pub kernel: Option<String>,
    pub up: Option<Duration>,
    /// In the last 1, 5 and 15 minutes.
    pub load: Option<[f32; 3]>,
    pub cores: Option<u32>,
    pub processes: Option<u32>,
    pub memory: Option<Room>,
    /// `None` also when there is none.
    pub swap: Option<Room>,
    /// The one of the system first, then the fullest.
    pub disks: Vec<Disk>,
    pub users: Option<u32>,
    /// Without those of IPv6: they are long, and nobody knows them by heart.
    pub addresses: Vec<String>,
    pub processor: Option<String>,
    /// What it runs in, when it is no machine of its own: `kvm`, `docker`, `wsl`.
    pub machine: Option<String>,
    /// What its own clock shows.
    pub clock: Option<String>,
    /// When and from where this user was here before.
    pub last: Option<String>,
    /// Refused sign-ins of the last day. Only root may know it.
    pub wrong: Option<u32>,
    /// The programs that worked most, and how much of one core each took.
    pub busy: Vec<(String, f32)>,
    /// Those with the most memory, in bytes.
    pub heavy: Vec<(String, u64)>,
    /// Those of Docker that run.
    pub containers: Option<u32>,
    /// Where it can be reached from outside.
    pub ports: Vec<u16>,
    /// The worst first.
    pub needs: Vec<Need>,
}

/// What is remembered of it until the next visit.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Seen {
    pub system: Option<String>,
    /// In percent, as the disk that is the fullest.
    pub memory: Option<u64>,
    pub disk: Option<u64>,
    /// The worst first.
    pub needs: Vec<String>,
    pub is_urgent: bool,
}

impl Health {
    pub fn seen(&self) -> Seen {
        let disks = self.disks.iter().map(|disk| disk.room.percent());
        Seen {
            system: self.system.clone(),
            memory: self.memory.map(Room::percent),
            disk: disks.max(),
            needs: self.needs.iter().map(|need| need.text.clone()).collect(),
            is_urgent: self.needs.iter().any(|need| need.is_urgent),
        }
    }
}

/// Runs a script there. It always ends in time, and gives what it has said until then, and whether
/// that is all.
pub(crate) async fn run(server: Arc<Server>, script: &str, patience: Duration) -> (Vec<u8>, bool) {
    let mut said = Vec::new();
    let asking = async {
        // As its input: every shell understands the one word.
        let mut errand = Errand::begin(server, "sh").await.ok()?;
        errand.tell(script).await.ok()?;
        errand.finish().await.ok()?;
        loop {
            match errand.hear().await? {
                ChannelMsg::Data { data } => {
                    let room = SAID.saturating_sub(said.len()).min(data.len());
                    said.extend(data.iter().take(room));
                }
                ChannelMsg::Close => return Some(()),
                ChannelMsg::Failure => return None,
                _ => {}
            }
        }
    };
    let is_whole = matches!(timeout(patience, asking).await, Ok(Some(())));
    (said, is_whole)
}

/// `None` when it runs no scripts, as a router, or says nothing.
pub(crate) async fn ask(server: Arc<Server>) -> Option<Health> {
    let (said, _) = run(server, SCRIPT, PATIENCE).await;
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    let now = now.map_or(0, |now| now.as_secs().try_into().unwrap_or(0));
    let health = read(&text(&said), now);
    (health != Health::default()).then_some(health)
}

/// What a script has said. A program there may be called anything: a name must not turn the text
/// around, nor hide in it.
pub(crate) fn text(said: &[u8]) -> String {
    let said = String::from_utf8_lossy(said);
    let letters = said.chars().map(|letter| match letter {
        '\n' | '\t' | '\r' => letter,
        _ if is_trick(letter) => '\u{fffd}',
        _ => letter,
    });
    letters.collect()
}

/// What a script says, by the names above each part.
pub(crate) fn parts(said: &str) -> HashMap<&str, Vec<&str>> {
    let mut parts: HashMap<&str, Vec<&str>> = HashMap::new();
    let mut part = "";
    for line in said.lines().map(str::trim) {
        if let Some(name) = line.strip_prefix('@') {
            part = name;
        } else if !line.is_empty() {
            parts.entry(part).or_default().push(line);
        }
    }
    parts
}

fn read(said: &str, now: i64) -> Health {
    let parts = parts(said);
    let lines = |name: &str| parts.get(name).map_or(&[][..], Vec::as_slice);
    let first = |name: &str| lines(name).first().copied();
    let load = first("load").map(|line| line.split_whitespace().collect::<Vec<_>>());
    let load = load.unwrap_or_default();
    let memory = |name: &str| {
        let line = lines("memory")
            .iter()
            .find_map(|line| line.strip_prefix(name))?;
        let kilobytes: u64 = line.split_whitespace().next()?.parse().ok()?;
        Some(kilobytes * 1024)
    };
    let room = |total: Option<u64>, free: Option<u64>| {
        let (total, free) = (total.filter(|total| *total > 0)?, free?);
        let used = total.saturating_sub(free);
        Some(Room { used, total })
    };
    let mut health = Health {
        system: first("system").map(|name| name.trim_matches('"').to_owned()),
        kernel: first("kernel").map(str::to_owned),
        up: first("up")
            .and_then(|line| line.split(['.', ' ']).next()?.parse().ok())
            .map(Duration::from_secs),
        load: match load[..] {
            [one, five, fifteen, ..] => {
                let all = [one.parse(), five.parse(), fifteen.parse()];
                match all {
                    [Ok(one), Ok(five), Ok(fifteen)] => Some([one, five, fifteen]),
                    _ => None,
                }
            }
            _ => None,
        },
        cores: first("cores").and_then(|line| line.parse().ok()),
        processes: load
            .get(3)
            .and_then(|both| both.split('/').nth(1)?.parse().ok()),
        memory: room(memory("MemTotal:"), memory("MemAvailable:")),
        swap: room(memory("SwapTotal:"), memory("SwapFree:")),
        disks: disks(lines("disks")),
        users: first("users").and_then(|line| line.parse().ok()),
        addresses: first("address")
            .into_iter()
            .flat_map(str::split_whitespace)
            .filter(|address| address.contains('.'))
            .map(str::to_owned)
            .collect(),
        processor: first("processor").map(processor),
        machine: first("machine")
            .filter(|kind| *kind != "none")
            .map(str::to_owned),
        clock: first("clock").map(str::to_owned),
        last: last(lines("last")),
        wrong: first("wrong").and_then(|line| line.parse().ok()),
        busy: programs(lines("busy"))
            .filter(|(_, share)| *share >= 1.)
            .take(PROGRAMS)
            .collect(),
        heavy: programs::<u64>(lines("heavy"))
            .map(|(name, kilobytes)| (name, kilobytes * 1024))
            .take(PROGRAMS)
            .collect(),
        containers: first("containers").and_then(|line| line.parse().ok()),
        ports: ports(lines("ports")),
        needs: Vec::new(),
    };
    let mut needs = of_room(&health);
    needs.extend(
        disks(lines("nodes"))
            .iter()
            .filter(|disk| disk.room.percent() >= 90)
            .map(|disk| Need {
                is_urgent: disk.room.percent() >= 97,
                text: format!(
                    "{} has room for few new files only: {}% of its entries are taken",
                    disk.place,
                    disk.room.percent()
                ),
            }),
    );
    let failed = lines("failed").iter().filter_map(|line| {
        let name = line.trim_start_matches(['\u{25cf}', '*', ' ']);
        let name = name.split_whitespace().next()?;
        Some(name.trim_end_matches(".service"))
    });
    needs.extend(of_services(&failed.collect::<Vec<_>>()));
    if first("restart").is_some() {
        needs.push(soon("Its updates need a restart".to_owned()));
    }
    needs.extend(of_updates(lines("updates")));
    let time = first("time").and_then(|line| line.parse::<i64>().ok());
    needs.extend(time.and_then(|time| of_clock(time - now)));
    needs.extend(of_password(lines("expiry"), time.unwrap_or(now)));
    // The order inside of both kinds stays.
    needs.sort_by_key(|need| !need.is_urgent);
    health.needs = needs;
    health
}

/// Without what every name of a processor has.
pub(crate) fn processor(name: &str) -> String {
    let name = name.replace("(R)", "").replace("(TM)", "");
    let words = name.split_whitespace().filter(|word| *word != "CPU");
    words.collect::<Vec<_>>().join(" ")
}

/// Of `last`, without the sign-in that asks.
fn last(lines: &[&str]) -> Option<String> {
    const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
    let over = lines
        .iter()
        .filter(|line| !line.contains("still logged in"));
    let mut found = over.filter_map(|line| {
        let words: Vec<_> = line.split_whitespace().collect();
        let day = words.iter().skip(2).position(|word| DAYS.contains(word))? + 2;
        let time = words.get(day..day + 4)?.join(" ");
        let from = words.get(2).filter(|_| day > 2);
        Some(from.map_or_else(|| time.clone(), |from| format!("{time} from {from}")))
    });
    found.next()
}

/// Of `ps`: a number and a name, without those that only look.
fn programs<N: FromStr>(lines: &[&str]) -> impl Iterator<Item = (String, N)> {
    lines.iter().filter_map(|line| {
        let (number, name) = line.split_once(char::is_whitespace)?;
        let name = name.trim();
        let is_own = ["ps", "sh", "sort", "head"].contains(&name);
        let number = number.parse().ok()?;
        (!is_own).then(|| (name.to_owned(), number))
    })
}

/// Of `ss`, without those that only the server itself can reach.
fn ports(lines: &[&str]) -> Vec<u16> {
    let open = lines.iter().filter_map(|line| {
        let (place, port) = line.split_whitespace().nth(3)?.rsplit_once(':')?;
        let is_inside = place.starts_with("127.") || place.starts_with("[::1]");
        port.parse().ok().filter(|_| !is_inside)
    });
    open.collect::<BTreeSet<_>>().into_iter().collect()
}

fn soon(text: String) -> Need {
    Need {
        is_urgent: false,
        text,
    }
}

/// Of `df -kP`, without what is no disk, or full by its nature.
pub(crate) fn disks(lines: &[&str]) -> Vec<Disk> {
    let mut seen = Vec::new();
    let mut disks: Vec<_> = lines
        .iter()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let device = words.next()?;
            let _all = words.next()?.parse::<u64>().ok()?;
            let used: u64 = words.next()?.parse().ok()?;
            let free: u64 = words.next()?.parse().ok()?;
            let place = words.skip(1).collect::<Vec<_>>().join(" ");
            let is_none = [
                "tmpfs", "devtmpfs", "overlay", "udev", "none", "shm", "efivarfs", "rootfs",
            ]
            .contains(&device)
                || ["/dev/loop", "/dev/sr"]
                    .iter()
                    .any(|it| device.starts_with(it))
                || ["/snap", "/run", "/dev", "/sys", "/proc", "/usr/lib/wsl"]
                    .iter()
                    .any(|other| place.starts_with(other));
            // The same one may stand at several places.
            if (is_none && place != "/") || used + free == 0 || seen.contains(&device) {
                return None;
            }
            seen.push(device);
            let room = Room {
                used: used * 1024,
                total: (used + free) * 1024,
            };
            Some(Disk { place, room })
        })
        .collect();
    disks.sort_by_key(|disk| (disk.place != "/", 100 - disk.room.percent()));
    disks
}

fn of_room(health: &Health) -> Vec<Need> {
    let mut needs = Vec::new();
    for disk in &health.disks {
        let percent = disk.room.percent();
        if percent >= 85 {
            needs.push(Need {
                is_urgent: percent >= 95,
                text: format!("Disk {} is {percent}% full", disk.place),
            });
        }
    }
    if let Some(percent) = health.memory.map(Room::percent)
        && percent >= 90
    {
        needs.push(Need {
            is_urgent: percent >= 96,
            text: format!("Memory is {percent}% full"),
        });
    }
    if let Some(percent) = health.swap.map(Room::percent)
        && percent >= 80
    {
        needs.push(soon(format!("Swap is {percent}% full")));
    }
    if let (Some([_, load, _]), Some(cores)) = (health.load, health.cores) {
        #[allow(clippy::cast_precision_loss, reason = "nobody has so many cores")]
        let share = load / cores.max(1) as f32;
        if share >= 1. {
            needs.push(Need {
                is_urgent: share >= 2.,
                text: format!("More work than it can do: load {load:.1} on {cores} cores"),
            });
        }
    }
    needs
}

fn of_services(failed: &[&str]) -> Option<Need> {
    let text = match failed {
        [] => return None,
        [one] => format!("The service {one} has failed"),
        [one, two, three] => format!("3 services have failed: {one}, {two}, {three}"),
        [one, two] => format!("2 services have failed: {one}, {two}"),
        [one, two, rest @ ..] => {
            let all = failed.len();
            format!(
                "{all} services have failed: {one}, {two} and {} more",
                rest.len()
            )
        }
    };
    Some(Need {
        is_urgent: true,
        text,
    })
}

/// In the words of Ubuntu and Debian. Others do not say it.
fn of_updates(lines: &[&str]) -> Option<Need> {
    let number = |line: &&str| line.split_whitespace().next()?.parse::<u32>().ok();
    let all = lines.iter().find(|line| line.contains("can be"));
    let all = all.and_then(number).filter(|all| *all > 0)?;
    let is_safety = |line: &&&str| line.contains("security update") && !line.contains("additional");
    let safety = lines.iter().find(is_safety).and_then(number);
    let safety = safety.filter(|count| *count > 0);
    Some(soon(match safety {
        Some(count) => format!("{all} updates are waiting, {count} of them for security"),
        None => format!("{all} updates are waiting"),
    }))
}

fn of_clock(ahead: i64) -> Option<Need> {
    let away = ahead.unsigned_abs();
    let time = match away {
        0..=90 => return None,
        91..=7200 => format!("{} min", away / 60),
        _ => format!("{} h", away / 3600),
    };
    let side = if ahead > 0 { "ahead of" } else { "behind" };
    Some(soon(format!("Its clock is {time} {side} this computer")))
}

/// Of `chage -l`.
fn of_password(lines: &[&str], now: i64) -> Option<Need> {
    let line = lines
        .iter()
        .find_map(|line| line.strip_prefix("Password expires"))?;
    let day = day(line.trim_start_matches([' ', '\t', ':']))?;
    let left = day - now.div_euclid(DAY);
    let text = match left {
        ..=-1 => "Your password has expired".to_owned(),
        0 => "Your password expires today".to_owned(),
        1 => "Your password expires tomorrow".to_owned(),
        2..=14 => format!("Your password expires in {left} days"),
        _ => return None,
    };
    Some(Need {
        is_urgent: left <= 3,
        text,
    })
}

/// `Jan 05, 2027` as a day since 1970.
fn day(text: &str) -> Option<i64> {
    const MONTHS: &str = "JanFebMarAprMayJunJulAugSepOctNovDec";
    let mut words = text.split([' ', ',']).filter(|word| !word.is_empty());
    let month = words.next().filter(|month| month.len() == 3)?;
    let month = i64::try_from(MONTHS.find(month)? / 3 + 1).ok()?;
    let day: i64 = words.next()?.parse().ok()?;
    let year: i64 = words.next()?.parse().ok()?;
    // The year begins in March, so that the odd day is its last.
    let year = if month <= 2 { year - 1 } else { year };
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let era = year.div_euclid(400);
    let of_era = year.rem_euclid(400);
    let days = of_era * 365 + of_era / 4 - of_era / 100 + of_year;
    Some(era * 146_097 + days - 719_468)
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::indexing_slicing,
        clippy::string_slice,
        reason = "a failed setup must fail the test"
    )]

    use super::*;

    /// 2026-12-29.
    const NOW: i64 = 1_798_502_400;

    const CALM: &str = "
@system
\"Ubuntu 24.04.3 LTS\"
@kernel
Linux 6.8.0-101-generic x86_64
@up
1053012.55 3900000.10
@load
0.64 0.50 0.41 1/298 12345
@cores
4
@memory
MemTotal:        8000000 kB
MemFree:          300000 kB
MemAvailable:    6560000 kB
SwapTotal:             0 kB
SwapFree:              0 kB
@time
1798502403
@restart
@updates
@users
1
@address
192.168.156.38 10.8.0.1 fe80::1
@processor
Intel(R)  Xeon(R) Silver 4310 CPU @ 2.10GHz
@machine
kvm
@clock
Tue 29 Dec 15:17 +05
@last
me       pts/1        10.0.0.5         Tue Dec 29 15:17   still logged in
me       pts/0        10.0.0.7         Mon Dec 28 17:36 - 17:37  (00:01)

wtmp begins Fri Oct  4 11:24:31 2024
@wrong
312
@busy
%CPU COMMAND
22.0 ps
17.5 php-fpm8.3
 1.2 Web Content
 0.0 systemd
@heavy
  RSS COMMAND
1048576 mysqld
 29440 snapd
@containers
3
@ports
LISTEN 0 511 0.0.0.0:443 0.0.0.0:*
LISTEN 0 128 [::]:22 [::]:*
LISTEN 0 128 0.0.0.0:22 0.0.0.0:*
LISTEN 0 80 127.0.0.1:3306 0.0.0.0:*
LISTEN 0 80 127.0.0.53%lo:53 0.0.0.0:*
@disks
Filesystem     1024-blocks     Used Available Capacity Mounted on
tmpfs               800000      1000    799000       1% /run
/dev/loop3           64000     64000         0     100% /snap/core/1
/dev/sr0            700000    700000         0     100% /media/cdrom
drivers          499083260 493955576   5127684      99% /usr/lib/wsl/drivers
/dev/sda2         59673600  30000000  27000000      53% /
/dev/sdb1        100000000  60000000  40000000      60% /srv/my data
/dev/sdb1        100000000  60000000  40000000      60% /again
@end
";

    fn needs(said: &str) -> Vec<String> {
        let needs = read(said, NOW).needs.into_iter();
        needs.map(|need| need.text).collect()
    }

    #[test]
    fn a_calm_server_needs_nothing() {
        let health = read(CALM, NOW);
        assert_eq!(health.system.as_deref(), Some("Ubuntu 24.04.3 LTS"));
        assert_eq!(health.up, Some(Duration::from_secs(1_053_012)));
        assert_eq!((health.cores, health.processes), (Some(4), Some(298)));
        assert_eq!(health.memory.unwrap().percent(), 18);
        assert_eq!(health.swap, None);
        assert_eq!(health.addresses, ["192.168.156.38", "10.8.0.1"]);
        let processor = health.processor.as_deref();
        assert_eq!(processor, Some("Intel Xeon Silver 4310 @ 2.10GHz"));
        assert_eq!(health.machine.as_deref(), Some("kvm"));
        assert_eq!(health.clock.as_deref(), Some("Tue 29 Dec 15:17 +05"));
        let last = health.last.as_deref();
        assert_eq!(last, Some("Mon Dec 28 17:36 from 10.0.0.7"));
        assert_eq!((health.wrong, health.containers), (Some(312), Some(3)));
        let busy = [
            ("php-fpm8.3".to_owned(), 17.5),
            ("Web Content".to_owned(), 1.2),
        ];
        assert_eq!(health.busy, busy);
        assert_eq!(health.heavy[0], ("mysqld".to_owned(), 1 << 30));
        assert_eq!(health.ports, [22, 443]);
        let disks: Vec<_> = health.disks.iter().map(|disk| &*disk.place).collect();
        assert_eq!(disks, ["/", "/srv/my data"]);
        assert_eq!(health.disks[0].room.percent(), 53);
        assert_eq!(health.needs, []);
    }

    #[test]
    fn what_needs_somebody_is_told_and_the_worst_first() {
        let said = "
@load
9.10 9.00 8.00 3/298 1
@cores
4
@memory
MemTotal: 1000 kB
MemAvailable: 80 kB
SwapTotal: 1000 kB
SwapFree: 100 kB
@time
1798502703
@restart
yes
@updates
142 updates can be applied immediately.
4 of these updates are standard security updates.
3 additional security updates can be applied with ESM Apps.
@expiry
Last password change\t\t: Oct 01, 2026
Password expires\t\t: Dec 31, 2026
@failed
\u{25cf} nginx.service loaded failed failed A web server
cron.service loaded failed failed Jobs
@disks
/dev/sda2 100 96 4 96% /
/dev/sdb1 100 86 14 86% /var
@nodes
/dev/sda2 100 92 8 92% /
";
        assert_eq!(
            needs(said),
            [
                "Disk / is 96% full",
                "More work than it can do: load 9.0 on 4 cores",
                "2 services have failed: nginx, cron",
                "Your password expires in 2 days",
                "Disk /var is 86% full",
                "Memory is 92% full",
                "Swap is 90% full",
                "/ has room for few new files only: 92% of its entries are taken",
                "Its updates need a restart",
                "142 updates are waiting, 4 of them for security",
                "Its clock is 5 min ahead of this computer",
            ]
        );
    }

    #[test]
    fn what_is_strange_or_cut_off_stays_unknown() {
        assert_eq!(read("% Invalid input detected", NOW), Health::default());
        assert_eq!(
            read("@load\nx y\n@memory\nMemTotal: z", NOW),
            Health::default()
        );
        let cut = &CALM[..CALM.find("@disks").unwrap() + 80];
        assert_eq!(read(cut, NOW).disks, []);
        assert_eq!(needs("@expiry\nPassword expires : never"), [] as [&str; 0]);
    }

    #[test]
    fn days_are_counted_as_the_calendar_does() {
        assert_eq!(day("Jan 01, 1970"), Some(0));
        assert_eq!(
            day("Feb 29, 2028").unwrap() + 1,
            day("Mar 01, 2028").unwrap()
        );
        assert_eq!(day("Dec 29, 2026"), Some(NOW / DAY));
        assert_eq!(day("never"), None);
    }
}
