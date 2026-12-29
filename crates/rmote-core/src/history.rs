//! The commands of one server, as they were typed.

use serde::{Deserialize, Serialize};

use crate::Stored;

/// So many are kept for each server.
const MOST: usize = 5000;
/// Longer ones are scripts that were pasted.
const LONGEST: usize = 4000;

/// A command that is over.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Done {
    pub command: String,
    /// Where it was typed.
    pub folder: Option<String>,
    /// Seconds since 1970, when it was over.
    pub at: u64,
    pub code: Option<i32>,
    /// In seconds.
    pub lasted: u64,
    /// So often in this folder.
    pub times: u32,
}

impl Done {
    /// Whether it did what it was asked to. Without a code nobody knows better.
    pub fn is_good(&self) -> bool {
        self.code.is_none_or(|code| code == 0)
    }
}

/// The latest is the last one. A command is there once for each folder.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct History {
    done: Vec<Done>,
}

impl Stored for History {
    const VERSION: u32 = 1;
}

/// Whether a command, as it was typed, may be written down.
pub fn may_be_kept(command: &str) -> bool {
    let is_wanted = !command.starts_with(char::is_whitespace) && !command.trim().is_empty();
    is_wanted && command.len() <= LONGEST && !has_secret(command)
}

impl History {
    pub fn done(&self) -> &[Done] {
        &self.done
    }

    pub fn add(&mut self, mut done: Done) {
        let is_same = |one: &Done| one.command == done.command && one.folder == done.folder;
        let before = self.done.iter().rposition(is_same);
        let before = before.map_or(0, |ix| self.done.remove(ix).times);
        done.times = before.saturating_add(done.times.max(1));
        self.done.push(done);
        let too_many = self.done.len().saturating_sub(MOST);
        self.done.drain(..too_many);
    }

    /// The latest command that goes on like this, one from the same folder first.
    pub fn suggest(&self, begun: &str, folder: Option<&str>) -> Option<&str> {
        if begun.trim().is_empty() {
            return None;
        }
        let goes_on = |one: &&Done| {
            let rest = one.command.strip_prefix(begun);
            // Several lines would not fit behind the cursor.
            rest.is_some_and(|rest| !rest.trim().is_empty() && !rest.contains('\n'))
        };
        let fits = || self.done.iter().rev().filter(goes_on);
        let is_here = |one: &&Done| folder.is_some() && one.folder.as_deref() == folder;
        let found = fits().find(is_here).or_else(|| fits().next())?;
        Some(&found.command)
    }

    /// Those with all of these words anywhere, the latest first, and each command only once.
    pub fn find(&self, part: &str, only_good: bool) -> Vec<&Done> {
        let part = part.to_lowercase();
        let words: Vec<_> = part.split_whitespace().collect();
        let mut seen = std::collections::HashSet::new();
        let fits = |one: &&Done| {
            let command = one.command.to_lowercase();
            (!only_good || one.is_good()) && words.iter().all(|word| command.contains(word))
        };
        let found = self.done.iter().rev().filter(fits);
        found
            .filter(|one| seen.insert(one.command.as_str()))
            .collect()
    }

    /// In every folder.
    pub fn forget(&mut self, command: &str) {
        self.done.retain(|one| one.command != command);
    }
}

/// Words that name a secret, wherever they stand in a longer name.
const NAMES: &[&str] = &[
    "password",
    "passwd",
    "passphrase",
    "pass",
    "pwd",
    "token",
    "secret",
    "api_key",
    "api-key",
    "apikey",
];
/// The beginnings of keys that well-known services give out.
const KEYS: &[&str] = &[
    "ghp_",
    "gho_",
    "ghs_",
    "github_pat_",
    "glpat-",
    "akia",
    "xoxb-",
    "xoxp-",
    "sk-ant-",
    "sk_live_",
];
const MYSQL: &[&str] = &[
    "mysql",
    "mysqldump",
    "mysqladmin",
    "mariadb",
    "mariadb-dump",
];

const LDAP: &[&str] = &[
    "ldapsearch",
    "ldapadd",
    "ldapmodify",
    "ldapdelete",
    "ldappasswd",
    "ldapwhoami",
];

/// Whether a password or a key seems to stand in it. Not every one can be known.
pub fn has_secret(command: &str) -> bool {
    let lower = command.to_lowercase();
    lower.contains("authorization")
        || lower.contains("sshpass")
        || lower.contains("chpasswd")
        || lower.contains("passwd --stdin")
        || lower.contains('|') && lower.contains("sudo -s ")
        || KEYS.iter().any(|key| has_word(&lower, key))
        || has_address(&lower)
        || NAMES.iter().any(|name| names_secret(&lower, name))
        || lower.match_indices("_key=").any(|(at, sign)| {
            let value = lower[at + sign.len()..].chars().next();
            value.is_some_and(|letter| !letter.is_whitespace() && letter != '$')
        })
        || is_given(command)
}

/// The key stands at the beginning of a word and goes on.
fn has_word(lower: &str, key: &str) -> bool {
    lower.match_indices(key).any(|(at, _)| {
        let before = lower[..at].chars().next_back();
        let rest = lower[at + key.len()..].chars();
        let long = rest.take_while(char::is_ascii_alphanumeric).count();
        !before.is_some_and(char::is_alphanumeric) && long >= 8
    })
}

/// `https://name:password@server`
fn has_address(lower: &str) -> bool {
    lower.split("://").skip(1).any(|rest| {
        let end = |letter: char| letter.is_whitespace() || matches!(letter, '/' | '"' | '\'');
        let place = rest.split(end).next().unwrap_or_default();
        let user = place.rsplit_once('@').map(|(user, _)| user);
        let password = user.and_then(|user| user.split_once(':'));
        password.is_some_and(|(_, password)| !password.is_empty() && !is_variable(password))
    })
}

/// The shell puts something in its place, so nothing is told by it.
fn is_variable(value: &str) -> bool {
    let value = value.strip_prefix('"').unwrap_or(value);
    let mut letters = value.strip_prefix('$').unwrap_or_default().chars();
    let first = letters.next();
    first.is_some_and(|letter| letter.is_alphabetic() || matches!(letter, '_' | '{' | '('))
}

fn is_of_name(letter: char) -> bool {
    letter.is_alphanumeric() || matches!(letter, '_' | '-')
}

/// `password=…`, `token: …` or `--secret …`.
fn names_secret(lower: &str, name: &str) -> bool {
    lower.match_indices(name).any(|(at, _)| {
        let begin = lower[..at].trim_end_matches(is_of_name);
        let word = &lower[begin.len()..at];
        // Such as `compass` and `bypass`.
        if name == "pass" && word.ends_with(char::is_alphabetic) {
            return false;
        }
        // Its value is somewhere else.
        if begin.ends_with('$') || begin.ends_with("${") {
            return false;
        }
        let rest = &lower[at + name.len()..];
        let after = rest.trim_start_matches(is_of_name);
        let tail = &rest[..rest.len() - after.len()];
        let is_end = tail.is_empty() || tail.starts_with(['_', '-']);
        let is_place = ["file", "path", "stdin", "name", "url"];
        if !is_end || is_place.iter().any(|end| tail.ends_with(end)) {
            return false;
        }
        let after = after.trim_start_matches(['"', '\'']);
        let value = if let Some(value) = after.strip_prefix(['=', ':']) {
            value.trim_start()
        } else if tail.is_empty() && word.starts_with('-') && after.starts_with(' ') {
            // An option, whose value is the next word and not another option.
            let value = after.trim_start();
            if value.starts_with('-') { "" } else { value }
        } else {
            ""
        };
        let first = value.trim_start_matches(['"', '\'']).chars().next();
        let has_value = first.is_some_and(|letter| {
            !letter.is_whitespace() && !matches!(letter, '|' | '&' | ';' | '>' | '<' | ')')
        });
        has_value && !is_variable(value)
    })
}

/// Programs that take a password by an option without a name.
fn is_given(command: &str) -> bool {
    let words: Vec<_> = command.split_whitespace().collect();
    let has = |names: &[&str]| {
        words.iter().any(|word| {
            let name = word.rsplit('/').next().unwrap_or_default();
            names.contains(&name)
        })
    };
    // Together with the option, or as the next word.
    let given = |option: &str| {
        let next = words.iter().skip(1).map(|word| Some(*word)).chain([None]);
        words.iter().zip(next).find_map(|(word, next)| {
            let rest = word.strip_prefix(option)?;
            if rest.is_empty() { next } else { Some(rest) }
        })
    };
    let is_said = |value: Option<&str>| value.is_some_and(|value| !is_variable(value));
    let with_user = |value: Option<&str>| {
        let value = value.map(|value| value.trim_matches(['"', '\'']));
        let password = value.and_then(|value| value.split_once(':'));
        password.is_some_and(|(_, password)| !password.is_empty() && !is_variable(password))
    };
    let glued = |word: &&str| word.starts_with("-p") && word.len() > 2 && !is_variable(&word[2..]);
    // Short options in one word, the last of which takes the next word: `-su name:password`.
    let joined = || {
        let is_joined = |word: &str| {
            let letters = word.strip_prefix('-').unwrap_or_default();
            letters.len() > 1
                && letters.ends_with('u')
                && letters.chars().all(|letter| letter.is_ascii_alphabetic())
        };
        let mut pairs = words.windows(2);
        pairs.any(|pair| is_joined(pair[0]) && with_user(Some(pair[1])))
    };
    let has_letter = |letter: char| {
        let mut options = words.iter().filter_map(|word| word.strip_prefix('-'));
        options.any(|option| !option.starts_with('-') && option.contains(letter))
    };
    has(MYSQL) && words.iter().any(glued)
        || has(&["curl"]) && joined()
        || has(&["htpasswd"]) && has_letter('b')
        || has(LDAP) && is_said(given("-w"))
        || has(&["smbclient", "rpcclient"]) && given("-U").is_some_and(|user| user.contains('%'))
        || has(&["curl"])
            && ["-u", "--user ", "--user", "-U"]
                .iter()
                .any(|it| with_user(given(it)))
        || has(&["docker", "podman"]) && words.contains(&"login") && is_said(given("-p"))
        || has(&["redis-cli"]) && is_said(given("-a"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn done(command: &str, folder: &str, at: u64) -> Done {
        Done {
            command: command.to_owned(),
            folder: Some(folder.to_owned()),
            at,
            code: Some(0),
            ..Done::default()
        }
    }

    fn history(commands: &[(&str, &str)]) -> History {
        let mut history = History::default();
        for (at, (command, folder)) in (0..).zip(commands) {
            history.add(done(command, folder, at));
        }
        history
    }

    #[test]
    fn secrets_are_not_kept() {
        for command in [
            "export DB_PASSWORD=hunter2",
            "PGPASSWORD='hun ter2' psql -h db",
            "mysql -u root -phunter2 shop",
            "/usr/bin/mysqldump --user=root --password=hunter2 shop",
            "mariadb -uroot -p'hunter2'",
            "curl -u admin:hunter2 https://example.com",
            "curl --user admin:hunter2 https://example.com",
            "curl -uadmin:hunter2 https://example.com",
            "curl -H 'Authorization: Bearer abc' https://example.com",
            "curl https://example.com/?api_key=abc123",
            "curl -d '{\"password\": \"hunter2\"}' https://example.com",
            "git clone https://me:hunter2@example.com/shop.git",
            "sshpass -p hunter2 ssh me@web",
            "vault login --token s.abc",
            "deploy --api-key abc123",
            "export AWS_SECRET_ACCESS_KEY=abc",
            "echo 'root:hunter2' | sudo chpasswd",
            "echo hunter2 | sudo -S apt update",
            "docker login -u me -p hunter2",
            "redis-cli -a hunter2 ping",
            "git remote set-url origin ghp_16C7e42F292c6912E7710c838347Ae178B4a",
            "mysql --passwd hunter2",
            "export DB_PASS=hunter2",
            "app --pass hunter2",
            "app -pass=hunter2",
            "curl -su me:hunter2 https://x",
            "curl -fsSLu 'me:hunter2' https://x",
            "openssl rsa -in a -passin pass:hunter2",
            "htpasswd -b users me hunter2",
            "htpasswd -nbB me hunter2",
            "ldapsearch -x -w hunter2 -b dc=shop",
            "smbclient //web/a -U me%hunter2",
            "PRIVATE_KEY=abc x",
            "ENCRYPTION_KEY=abc ./run",
        ] {
            assert!(!may_be_kept(command), "{command}");
        }
    }

    #[test]
    fn usual_commands_are_kept() {
        for command in [
            "passwd",
            "sudo passwd me",
            "pwd",
            "git commit -m \"token bucket\"",
            "docker run -v $PWD:/app -v \"$(pwd):/src\" node",
            "mysql -u root -p shop",
            "mysql -P3306 -h db",
            "mysql -u root -p\"$DB_PASSWORD\"",
            "docker login --password-stdin < file",
            "kubectl get secret shop",
            "cat /run/secrets/token",
            "curl -u admin https://example.com",
            "curl -H \"X-Token: $TOKEN\" https://example.com",
            "psql \"postgres://shop:$PASS@db/shop\"",
            "ssh -p 2222 me@web",
            "docker run -p 80:80 nginx",
            "grep -r password .",
            "ls --token-file=/etc/token",
            "vim password.txt && mkdir -p a/b",
            "./compass --all",
            "make pass",
            "curl -sSL https://example.com:443/a",
            "openssl rsa -passin env:SECRET",
            "htpasswd -c users me",
            "ls -w 80",
            "ssh-keygen -t ed25519 -f key=a",
            "KEY=a env",
        ] {
            assert!(may_be_kept(command), "{command}");
        }
    }

    #[test]
    fn a_line_with_a_space_first_is_not_kept() {
        assert!(!may_be_kept(" ls"));
        assert!(!may_be_kept(""));
        assert!(!may_be_kept(&"x".repeat(5000)));
        assert!(may_be_kept("ls"));
    }

    #[test]
    fn the_same_command_counts_up() {
        let history = history(&[("ls", "/a"), ("make", "/a"), ("ls", "/a"), ("ls", "/b")]);
        let all: Vec<_> = history.done().iter().collect();
        let all: Vec<_> = all
            .iter()
            .map(|it| (&*it.command, it.times, it.at))
            .collect();
        assert_eq!(all, [("make", 1, 1), ("ls", 2, 2), ("ls", 1, 3)]);
        // Whoever looks for a command wants it once.
        let found: Vec<_> = history.find("", false).iter().map(|it| it.at).collect();
        assert_eq!(found, [3, 1]);
    }

    #[test]
    fn the_oldest_go_after_five_thousand() {
        let mut history = History::default();
        for at in 0..5010 {
            history.add(done(&format!("echo {at}"), "/", at));
        }
        assert_eq!(history.done().len(), 5000);
        assert_eq!(history.done()[0].command, "echo 10");
    }

    #[test]
    fn the_folder_comes_first() {
        let history = history(&[("make all", "/a"), ("make test", "/b"), ("make ", "/b")]);
        assert_eq!(history.suggest("make", Some("/a")), Some("make all"));
        assert_eq!(history.suggest("make", Some("/b")), Some("make test"));
        assert_eq!(history.suggest("make", Some("/c")), Some("make test"));
        assert_eq!(history.suggest("make", None), Some("make test"));
        let mut several = history.clone();
        several.add(done("make a\nmake b", "/a", 9));
        assert_eq!(several.suggest("make", Some("/a")), Some("make all"));
        for nothing in ["make all", "", "  ", "x"] {
            assert_eq!(history.suggest(nothing, Some("/a")), None, "{nothing:?}");
        }
    }

    #[test]
    fn any_words_find_a_command() {
        let mut history = history(&[
            ("systemctl restart nginx", "/"),
            ("tail -f /var/log/nginx", "/"),
        ]);
        history.add(Done {
            code: Some(1),
            ..done("nginx -t", "/", 9)
        });
        let find = |part, only_good| -> Vec<_> {
            let found = history.find(part, only_good);
            found.into_iter().map(|it| it.command.as_str()).collect()
        };
        assert_eq!(find("NGINX", false).len(), 3);
        assert_eq!(find("nginx rest", false), ["systemctl restart nginx"]);
        assert_eq!(find("nginx", true).len(), 2);
        history.forget("nginx -t");
        assert_eq!(history.find("nginx", false).len(), 2);
    }
}
