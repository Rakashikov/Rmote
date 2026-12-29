//! Which words a command line can go on with, in which order, and what a choice does to the line.

use std::{
    collections::{HashMap, HashSet},
    ops::Range,
};

use rmote_core::{Asked, History, Offered};
use rmote_terminal::{Line, Word, is_only_data, words};

use crate::explained;

/// These go to a folder, or do something with one.
const OF_FOLDERS: &[&str] = &["cd", "pushd", "rmdir"];
const OF_PROJECTS: &[&str] = &[
    "make",
    "gmake",
    "gnumake",
    "pmake",
    "colormake",
    "just",
    "rake",
    "ant",
    "gradle",
    "gradlew",
    "mvn",
    "mvnw",
    "task",
    "npm",
    "yarn",
    "pnpm",
    "composer",
    "invoke",
    "scons",
    "bazel",
    "vagrant",
];
/// Signs that a shell would not take as they are.
const SPECIAL: &str = " \t!\"#$&'()*;<>?[\\]^`{|}";

/// How often each word was used, and whether its signs are for the shell.
pub(crate) type Used = HashMap<String, (u32, bool)>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Choice {
    /// Of a path only the piece after its last slash.
    pub text: String,
    pub why: Option<&'static str>,
    /// It was used in this place before.
    pub from_history: bool,
    /// A pattern or a variable: its signs are for the shell.
    pub is_raw: bool,
}

/// What has to be done to the line: so many letters to the right, so many away, and then these.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Edit {
    pub right: usize,
    pub delete: usize,
    pub text: String,
}

/// How the word is written that is being typed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Quote {
    None,
    /// It has begun with this sign, and the other one is still missing.
    Open(char),
}

/// The word that the cursor is at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Aim {
    /// Its command, from the name on. Without quotes.
    pub words: Vec<String>,
    pub at: usize,
    /// Nothing stands after the cursor: what is there is only gone on with.
    is_end: bool,
    /// The letters of the word on the line.
    range: Range<usize>,
    cursor: usize,
    quote: Quote,
    /// `systemctl supervisor `: an action goes before the unit, which is all this.
    unit: Option<Unit>,
    is_target: bool,
}

/// As it stands on the line.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Unit {
    start: usize,
    raw: String,
}

/// `None` when there is nothing to offer.
pub(crate) fn aim(line: &Line) -> Option<Aim> {
    if line.text.trim().is_empty() || !is_only_data(&line.text) {
        return None;
    }
    let is_end = line.is_at_end();
    let all = words(&line.text);
    let here = |range: &Range<usize>| (range.start..=range.end).contains(&line.cursor);
    let ix = if is_end {
        all.len() - 1
    } else {
        all.iter()
            .position(|word| !word.range.is_empty() && here(&word.range))?
    };
    let word = &all[ix];
    let start = all[..=ix].iter().rposition(|word| word.begins_command)?;
    let after = all[ix + 1..].iter().position(|word| word.begins_command);
    let end = after.map_or(all.len(), |after| ix + 1 + after);
    let mut command: Vec<_> = all[start..end].iter().map(|it| it.text.clone()).collect();
    let mut at = ix - start;
    let raw_of = |range: &Range<usize>| -> String {
        let letters = line.text.chars().skip(range.start);
        letters.take(range.len()).collect()
    };
    let raw = raw_of(&word.range);
    let quote = quote_of(&raw, &word.text, is_end)?;
    if raw.starts_with(['>', '<', '&', '|', ';', '(']) || at == 0 && raw.is_empty() {
        return None;
    }
    // `> file` belongs to the shell and not to the command.
    let is_target = at > 0 && command[at - 1].ends_with(['>', '<']);
    if is_target {
        command = vec!["cat".to_owned(), command.swap_remove(at)];
        at = 1;
    }
    let mut unit = None;
    if is_end && at == 2 && command[0] == "systemctl" && !command[1].starts_with('-') {
        let knows = explained::command("systemctl");
        if knows.is_some_and(|it| it.explain(&command[1]).is_none()) && !is_action(&command[1]) {
            let range = &all[ix - 1].range;
            unit = Some(Unit {
                start: range.start,
                raw: raw_of(range),
            });
            command.remove(1);
            at = 1;
        }
    }
    let aim = Aim {
        words: command,
        at,
        is_end,
        range: word.range.clone(),
        cursor: line.cursor,
        quote,
        unit,
        is_target,
    };
    (!aim.is_complete()).then_some(aim)
}

/// Those that are too rare to be explained. A unit has no such name.
fn is_action(word: &str) -> bool {
    let rare = [
        "isolate",
        "preset",
        "link",
        "revert",
        "clean",
        "freeze",
        "thaw",
        "suspend",
        "hibernate",
        "halt",
        "rescue",
        "emergency",
        "default",
        "import-environment",
        "reenable",
        "try-restart",
        "set-default",
        "get-default",
        "set-property",
        "show-environment",
        "help",
        "add-wants",
    ];
    let begins = ["list-", "is-", "reload-", "reset-", "daemon-"];
    rare.contains(&word) || begins.iter().any(|begin| word.starts_with(begin))
}

fn quote_of(raw: &str, text: &str, is_end: bool) -> Option<Quote> {
    if raw == text {
        return Some(Quote::None);
    }
    let first = raw.chars().next().filter(|sign| matches!(sign, '"' | '\''));
    if let Some(sign) = first {
        let is_open = &raw[1..] == text;
        return (is_end && is_open).then_some(Quote::Open(sign));
    }
    // `my\ file` can be gone on with. A mixture of everything is left alone.
    let is_plain = !raw.contains(['"', '\'']);
    is_plain.then_some(Quote::None)
}

impl Aim {
    fn name(&self) -> &str {
        self.words[0].rsplit('/').next().unwrap_or_default()
    }

    fn word(&self) -> &str {
        &self.words[self.at]
    }

    /// The folder in front of what can be chosen, with its slash.
    fn way(&self) -> &str {
        let word = self.word();
        word.rfind('/').map_or("", |at| &word[..=at])
    }

    /// The letters that a choice has to begin with.
    pub fn begun(&self) -> &str {
        if self.is_end {
            &self.word()[self.way().len()..]
        } else {
            ""
        }
    }

    /// It has all its words. Options can always follow.
    fn is_complete(&self) -> bool {
        if self.at == 0 || self.is_target {
            return false;
        }
        let ends = explained::command(self.name()).and_then(|it| it.ends);
        let before = &self.words[1..self.at];
        let count = before.iter().filter(|word| !word.starts_with('-')).count();
        ends.is_some_and(|ends| count >= ends) && !self.word().starts_with('-')
    }

    /// Where the word begins that stays while a list is open: a path is one.
    pub fn start(&self) -> usize {
        self.range.start
    }

    /// To know its words the program reads the project, and may run something of it.
    pub fn runs_project(&self) -> bool {
        self.at > 0 && OF_PROJECTS.contains(&self.name())
    }

    pub fn is_same_word(&self, other: &Self) -> bool {
        self.range.start == other.range.start
            && self.words[..self.at] == other.words[..other.at]
            && self.way() == other.way()
            && self.is_end == other.is_end
    }

    /// What the server has to know. It is asked for every word that fits, so that further letters
    /// need no other answer.
    pub fn asked(&self, folder: Option<Vec<u8>>) -> Asked {
        let mut words = self.words.clone();
        let word = &mut words[self.at];
        if !self.is_end {
            word.truncate(word.rfind('/').map_or(0, |at| at + 1));
            if self.word().starts_with('-') {
                "-".clone_into(word);
            }
        }
        let knows = explained::command(self.name());
        Asked {
            words,
            at: self.at,
            folder,
            takes_files: self.is_target || knows.is_some_and(|it| it.takes_files),
        }
    }

    fn wants_folders(&self) -> bool {
        OF_FOLDERS.contains(&self.name()) && self.at > 0
    }

    fn may_be(&self, piece: &str) -> bool {
        let is_option = piece.starts_with('-');
        piece.starts_with(self.begun())
            && (self.is_end || piece != &self.word()[self.way().len()..])
            && (!self.is_end || piece != self.begun())
            && is_option == (self.way().is_empty() && self.word().starts_with('-'))
            && (!self.wants_folders() || piece.ends_with('/'))
            && !piece.is_empty()
    }

    /// The best ones first.
    pub fn choices(&self, offered: &[Offered], used: &Used) -> Vec<Choice> {
        let way = self.way();
        let knows = explained::with_words_at(&self.words, self.at);
        let own = knows.filter(|it| it.at == self.at || self.word().starts_with('-'));
        let explain = |piece: &str| {
            if self.at == 0 {
                explained::command(piece).map(|it| it.why)
            } else if way.is_empty() {
                own.and_then(|it| it.explain(piece))
            } else {
                None
            }
        };
        let mut pieces: Vec<&str> = offered
            .iter()
            .filter_map(|one| one.text.strip_prefix(way))
            .collect();
        // Without an answer of the server there is what RMote knows itself.
        if pieces.is_empty() && way.is_empty() {
            pieces.extend(own.iter().flat_map(|it| it.words.iter().map(|word| word.0)));
        }
        let names: HashSet<&str> = pieces.iter().copied().collect();
        let is_offered = |piece: &str| names.contains(piece);
        let takes_words = way.is_empty() && !self.wants_folders();
        let mut before: Vec<_> = used.iter().filter(|_| takes_words).collect();
        before.sort_by_key(|(_, times)| std::cmp::Reverse(times.0));
        let mut seen = HashSet::new();
        let old = before.into_iter().map(|(word, _)| word.as_str());
        let all = pieces.into_iter().chain(old);
        let mut all: Vec<_> = all
            .filter(|piece| self.may_be(piece) && seen.insert((*piece).to_owned()))
            .map(|piece| {
                let old = used.get(&format!("{way}{piece}")).copied();
                let (times, is_raw) = old.unwrap_or_default();
                let choice = Choice {
                    text: piece.to_owned(),
                    why: explain(piece),
                    from_history: times > 0,
                    // A file with such a name is only a file.
                    is_raw: is_raw && !is_offered(piece),
                };
                (times, choice)
            })
            .collect();
        // What nobody has used yet is more likely one of the well-known ones.
        let place = |choice: &Choice| {
            let mut known = own.iter().flat_map(|it| &it.words);
            let place = known.position(|(word, _)| *word == choice.text);
            place.unwrap_or(usize::MAX)
        };
        all.sort_by_cached_key(|(times, choice)| {
            (
                std::cmp::Reverse(*times),
                place(choice),
                choice.text.clone(),
            )
        });
        all.into_iter().map(|(_, choice)| choice).collect()
    }

    /// How often each word stood in this place before, and whether its signs are for the shell.
    pub fn used(&self, history: &History) -> Used {
        let mut used = Used::new();
        let name = if self.at == 0 {
            ""
        } else {
            self.words[0].as_str()
        };
        for done in history.done() {
            if !done.command.contains(name) || !done.is_good() {
                continue;
            }
            let all = words(&done.command);
            for (start, word) in all.iter().enumerate() {
                if !word.begins_command {
                    continue;
                }
                let mut before = all[start..].iter().zip(&self.words[..self.at]);
                let is_same = before.all(|(one, own)| one.text == *own);
                let next = all.get(start + self.at).filter(|_| is_same);
                let next = next.filter(|next| self.at == 0 || !next.begins_command);
                if let Some(next) = next.filter(|next| !next.text.is_empty()) {
                    let Some(is_raw) = is_raw(&done.command, next) else {
                        continue;
                    };
                    let one = used.entry(next.text.clone()).or_default();
                    *one = (one.0 + done.times, is_raw);
                }
            }
        }
        used
    }

    /// What a choice does to this line. `None` when it does not fit there any more.
    pub fn edit(&self, choice: &Choice) -> Option<Edit> {
        let piece = &choice.text;
        if !self.may_be(piece) {
            return None;
        }
        let is_open = piece.ends_with(['/', '=']);
        let space = if is_open { "" } else { " " };
        if let Some(unit) = &self.unit {
            return Some(Edit {
                right: 0,
                delete: self.range.end - unit.start,
                text: format!("{piece} {} ", unit.raw),
            });
        }
        if self.is_end {
            let rest = &piece[self.begun().len()..];
            let text = match self.quote {
                Quote::None if choice.is_raw => rest.to_owned(),
                Quote::None => escaped(rest),
                Quote::Open(_) if choice.is_raw => return None,
                Quote::Open('\'') if rest.contains('\'') => return None,
                Quote::Open('"') if rest.contains(['"', '$', '`', '\\', '!']) => return None,
                Quote::Open(_) if is_open => rest.to_owned(),
                Quote::Open(sign) => format!("{rest}{sign}"),
            };
            return Some(Edit {
                text: text + space,
                ..Edit::default()
            });
        }
        let way = self.way();
        // `~` at the beginning means the home folder, and stays.
        Some(Edit {
            right: self.range.end - self.cursor,
            delete: self.range.len(),
            text: if choice.is_raw {
                piece.clone()
            } else {
                escaped(way) + &escaped(piece)
            },
        })
    }
}

/// Whether a word of an old command has signs that the shell shall read. `None` when it belongs to
/// the shell alone, or cannot be written again.
fn is_raw(command: &str, word: &Word) -> Option<bool> {
    if !word.text.contains(|letter| SPECIAL.contains(letter)) {
        return Some(false);
    }
    let letters = command.chars().skip(word.range.start);
    let raw: String = letters.take(word.range.len()).collect();
    if raw == word.text {
        let is_shells = raw.contains(['<', '>', '(', ')', '`', '#']);
        return (!is_shells).then_some(true);
    }
    // In these quotes a variable is still one.
    let is_mixed = raw.contains('"') && raw.contains(['$', '`']);
    (!is_mixed).then_some(false)
}

fn escaped(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for letter in text.chars() {
        if SPECIAL.contains(letter) {
            escaped.push('\\');
        }
        escaped.push(letter);
    }
    escaped
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]
mod tests {
    use rmote_core::Done;

    use super::*;

    /// The cursor is at the sign `|`, or at the end.
    fn line(text: &str) -> Line {
        let cursor = text.find('|').filter(|_| !text.contains(" | "));
        let plain = cursor.map_or_else(|| text.to_owned(), |_| text.replacen('|', "", 1));
        Line {
            cursor: cursor.map_or(plain.chars().count(), |at| text[..at].chars().count()),
            text: plain,
            row: 0,
            column: 0,
            columns: 80,
            has_suggestion: false,
        }
    }

    fn offered(all: &[&str]) -> Vec<Offered> {
        let one = |text: &&str| Offered {
            text: (*text).to_owned(),
            is_file: text.contains('/'),
        };
        all.iter().map(one).collect()
    }

    fn history(all: &[&str]) -> History {
        let mut history = History::default();
        for command in all {
            history.add(Done {
                command: (*command).to_owned(),
                ..Done::default()
            });
        }
        history
    }

    fn pieces(text: &str, server: &[&str], old: &[&str]) -> Vec<String> {
        let Some(aim) = aim(&line(text)) else {
            return Vec::new();
        };
        let all = aim.choices(&offered(server), &aim.used(&history(old)));
        all.into_iter().map(|choice| choice.text).collect()
    }

    /// Plays the line editor of the shell.
    fn after(text: &str, piece: &str) -> String {
        let line = line(text);
        let choice = Choice {
            text: piece.to_owned(),
            why: None,
            from_history: false,
            is_raw: false,
        };
        let edit = aim(&line).unwrap().edit(&choice).unwrap();
        let mut letters: Vec<char> = line.text.chars().collect();
        let mut cursor = line.cursor + edit.right;
        assert!(cursor <= letters.len());
        letters.drain(cursor - edit.delete..cursor);
        cursor -= edit.delete;
        letters.splice(cursor..cursor, edit.text.chars());
        letters.into_iter().collect()
    }

    const ACTIONS: &[&str] = &["restart", "cat", "status", "stop", "reload"];

    #[test]
    fn at_the_end_only_missing_letters_are_typed() {
        let lines = [
            "s",
            "sys",
            "systemctl ",
            "systemctl st",
            "systemctl status s",
            "sudo systemctl re",
            "cd ",
            "cd st",
            "cd storage/",
            "cd /var/l",
            "cat ~/.b",
            "ls -",
            "ls --co",
            "git ",
            "git checkout ma",
            "docker logs ",
            "a && s",
            "ps aux | gr",
            "make; st",
            "echo a > st",
            "tar -czf a.tar.gz st",
            "service cron ",
            "service cron re",
            "grep --col",
            "X=1 sys",
            "cat \"my fi",
            "cat 'my fi",
            "cat my\\ fi",
            "kill -",
            "sudo -u www-data ph",
        ];
        assert_eq!(lines.len(), 30);
        for text in lines {
            let own = line(text);
            let aim = aim(&own).unwrap_or_else(|| panic!("{text}"));
            let way = aim.way();
            let server: Vec<_> = ["storage/", "status", "file 1", "--color=", "x"]
                .map(|end| format!("{way}{}{end}", aim.begun()))
                .to_vec();
            let server: Vec<_> = server.iter().map(String::as_str).collect();
            let choices = aim.choices(&offered(&server), &Used::new());
            assert!(!choices.is_empty(), "{text}");
            for choice in choices {
                let edit = aim.edit(&choice).unwrap();
                assert_eq!((edit.right, edit.delete), (0, 0), "{text}");
                assert!(!edit.text.is_empty() && !edit.text.contains(char::is_control));
            }
        }
    }

    #[test]
    fn a_path_goes_on_after_its_last_slash() {
        let server = ["storage/logs/", "storage/framework/"];
        assert_eq!(pieces("cd storage/", &server, &[]), ["framework/", "logs/"]);
        assert_eq!(after("cd storage/", "logs/"), "cd storage/logs/");
        assert_eq!(after("cd storage/lo", "logs/"), "cd storage/logs/");
        assert_eq!(after("cat /etc/ho", "hosts"), "cat /etc/hosts ");
        assert_eq!(after("cat /etc/ho|st x", "hosts"), "cat /etc/hosts x");
    }

    #[test]
    fn cd_offers_only_folders() {
        let server = ["app/", "a.txt"];
        assert_eq!(pieces("cd ", &server, &["cd /var/www"]), ["app/"]);
        assert_eq!(pieces("cat ", &server, &[]), ["a.txt", "app/"]);
    }

    #[test]
    fn nothing_is_offered_where_nothing_fits() {
        let server = ["supervisor", "status", "a.txt"];
        for text in [
            "",
            "   ",
            "uptime ",
            "clear ",
            "pwd ",
            "sudo whoami ",
            "systemctl status supervisor ",
            "systemctl status supervisor n",
            "service cron stop ",
            "echo $(ls ",
            "sudo ",
            "ls | ",
            "a &&",
        ] {
            assert_eq!(
                pieces(text, &server, &["uptime x"]),
                Vec::<String>::new(),
                "{text:?}"
            );
        }
    }

    #[test]
    fn options_wait_for_a_dash() {
        let server = ["-l", "--all", "src/"];
        assert_eq!(pieces("ls ", &server, &["ls -t"]), ["src/"]);
        assert_eq!(pieces("ls -", &server, &["ls -t"]), ["-t", "-l", "--all"]);
        assert_eq!(pieces("uptime -", &["-p"], &[]), ["-p"]);
    }

    #[test]
    fn another_word_replaces_only_its_own() {
        let text = "systemctl restart| supervisor";
        assert_eq!(
            pieces(text, ACTIONS, &[]),
            ["status", "stop", "reload", "cat"]
        );
        assert_eq!(after(text, "status"), "systemctl status supervisor");
        assert_eq!(
            after("systemctl re|start supervisor", "stop"),
            "systemctl stop supervisor"
        );
        let asked = aim(&line(text)).unwrap().asked(None);
        assert_eq!((asked.words[1].as_str(), asked.at), ("", 1));
        // Only options in the place of an option.
        assert_eq!(pieces("ls -l| src", &["-a", "-l", "x"], &[]), ["-a"]);
    }

    #[test]
    fn an_action_after_a_unit_goes_before_it() {
        assert_eq!(pieces("systemctl supervisor ", ACTIONS, &[]).len(), 5);
        assert_eq!(
            after("systemctl supervisor ", "status"),
            "systemctl status supervisor "
        );
        assert_eq!(
            after("sudo systemctl shop.service re", "reload"),
            "sudo systemctl reload shop.service "
        );
        let asked = aim(&line("systemctl supervisor st")).unwrap().asked(None);
        assert_eq!(asked.words, ["systemctl", "st"]);
        // This is an action, and units follow.
        assert_eq!(
            after("systemctl list-units s", "ssh"),
            "systemctl list-units ssh "
        );
    }

    #[test]
    fn service_keeps_its_order() {
        assert_eq!(
            after("service supervisor ", "status"),
            "service supervisor status "
        );
        // Without an answer of the server.
        assert_eq!(
            pieces("service supervisor st", &[], &[]),
            ["status", "start", "stop"]
        );
        assert_eq!(pieces("docker compose u", &[], &[]), ["up"]);
    }

    #[test]
    fn what_is_used_often_comes_first() {
        let old = [
            "systemctl stop a",
            "systemctl stop b",
            "systemctl reload a",
            "sudo systemctl reload b",
            "x && systemctl reload c",
        ];
        let all = pieces("systemctl ", ACTIONS, &old);
        assert_eq!(all[..2], ["reload", "stop"]);
        let aim = aim(&line("systemctl r")).unwrap();
        let choices = aim.choices(&offered(ACTIONS), &aim.used(&history(&old)));
        assert_eq!(
            choices[0].why,
            Some("Read its settings again, without a stop")
        );
        assert!(choices[0].from_history && !choices[1].from_history);
        assert_eq!(pieces("ssh ", &[], &["ssh web-01"]), ["web-01"]);
        assert_eq!(
            pieces("sy", &["sync", "systemctl"], &["systemctl a"]),
            ["systemctl", "sync"]
        );
    }

    #[test]
    fn sudo_and_pipes_begin_anew() {
        for text in [
            "sudo systemctl re",
            "ls | systemctl re",
            "a;systemctl re",
            "sudo -u me systemctl re",
        ] {
            let aim = aim(&line(text)).unwrap();
            assert_eq!(
                (aim.words, aim.at),
                (vec!["systemctl".to_owned(), "re".to_owned()], 1)
            );
        }
        let aim = aim(&line("systemctl st| ssh && uptime")).unwrap();
        assert_eq!(aim.words, ["systemctl", "st", "ssh"]);
    }

    #[test]
    fn a_name_with_a_space_is_quoted() {
        assert_eq!(after("cat my", "my file$1"), "cat my\\ file\\$1 ");
        assert_eq!(after("cat \"my", "my file"), "cat \"my file\" ");
        assert_eq!(after("cat 'my", "my $file"), "cat 'my $file' ");
        assert_eq!(after("cat my\\ f", "my file"), "cat my\\ file ");
        assert_eq!(after("cd 'my", "my dir/"), "cd 'my dir/");
        assert!(aim(&line("cat a'b'\"c")).is_none());
    }

    #[test]
    fn a_folder_gets_no_space() {
        assert_eq!(after("ls s", "src/"), "ls src/");
        assert_eq!(after("ls --c", "--color="), "ls --color=");
        assert_eq!(after("ls s", "src"), "ls src ");
    }

    #[test]
    fn a_changed_line_gets_no_keys() {
        let choice = pieces("git che", &["checkout"], &[]);
        assert_eq!(choice, ["checkout"]);
        let choice = Choice {
            text: "checkout".to_owned(),
            why: None,
            from_history: false,
            is_raw: false,
        };
        assert_eq!(aim(&line("git com")).unwrap().edit(&choice), None);
        assert_eq!(aim(&line("git checkout")).unwrap().edit(&choice), None);
    }

    #[test]
    fn a_word_of_the_history_is_typed_as_it_was() {
        let old = [
            "rm *.log",
            "rm $HOME/a",
            "rm 'my file'",
            "rm x 2>/dev/null",
            "rm x >out",
        ];
        let choose = |begun: &str, text: &str| {
            let line = line(begun);
            let aim = aim(&line).unwrap();
            let all = aim.choices(&[], &aim.used(&history(&old)));
            let choice = all.iter().find(|choice| choice.text == text)?;
            Some(begun.to_owned() + &aim.edit(choice)?.text)
        };
        assert_eq!(choose("rm ", "*.log").as_deref(), Some("rm *.log "));
        assert_eq!(choose("rm $", "$HOME/a").as_deref(), Some("rm $HOME/a "));
        assert_eq!(choose("rm ", "my file").as_deref(), Some("rm my\\ file "));
        let all = pieces("rm x ", &[], &old);
        assert!(!all.iter().any(|one| one.contains('>')), "{all:?}");
    }
}
