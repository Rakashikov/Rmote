//! What usual commands do, and which of them take files or nothing at all.

use std::{collections::HashMap, sync::LazyLock};

#[derive(Default)]
pub(crate) struct Command {
    pub why: &'static str,
    /// It takes names of files.
    pub takes_files: bool,
    /// So many words follow it, and then it is complete.
    pub ends: Option<usize>,
    /// Its words stand at this place.
    pub at: usize,
    pub words: Vec<(&'static str, &'static str)>,
}

static ALL: LazyLock<HashMap<&'static str, Command>> =
    LazyLock::new(|| read(include_str!("explained.txt")));

fn read(text: &'static str) -> HashMap<&'static str, Command> {
    let mut all: HashMap<&'static str, Command> = HashMap::new();
    let mut last = "";
    for line in text.lines().filter(|line| !line.starts_with('#')) {
        if let Some(word) = line.strip_prefix('\t') {
            let command = all.entry(last).or_default();
            command.words.extend(word.split_once('|'));
            continue;
        }
        let mut parts = line.splitn(3, '|');
        last = parts.next().unwrap_or_default();
        let marks = parts.next().unwrap_or_default();
        let number = |name| {
            let mut marks = marks.split(' ');
            marks.find_map(|mark| mark.strip_prefix(name)?.parse().ok())
        };
        let command = Command {
            why: parts.next().unwrap_or_default(),
            takes_files: marks.split(' ').any(|mark| mark == "files"),
            ends: number("ends="),
            at: number("at=").unwrap_or_else(|| last.split(' ').count()),
            words: Vec::new(),
        };
        all.insert(last, command);
    }
    all
}

/// The first word, without a path.
pub(crate) fn command(name: &str) -> Option<&'static Command> {
    ALL.get(name.rsplit('/').next().unwrap_or_default())
}

/// The one whose words can stand at this place, such as `docker compose`.
pub(crate) fn with_words_at(words: &[String], at: usize) -> Option<&'static Command> {
    let first = words.first()?.rsplit('/').next()?;
    let both = words.get(1).filter(|_| at >= 2);
    let both = both.and_then(|second| ALL.get(format!("{first} {second}").as_str()));
    let own = ALL.get(first);
    both.or(own)
}

impl Command {
    pub fn explain(&self, word: &str) -> Option<&'static str> {
        let found = self.words.iter().find(|(one, _)| *one == word);
        found.map(|(_, why)| *why)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_explanation_is_short() {
        assert!(ALL.len() >= 40);
        for (name, command) in &*ALL {
            let words = command.words.iter().map(|(_, why)| *why);
            for why in words.chain([command.why]) {
                let count = why.chars().count();
                assert!((1..=48).contains(&count), "{name}: {why}");
            }
        }
    }

    #[test]
    fn commands_know_their_words() {
        let words: Vec<_> = ["docker", "compose", ""].map(str::to_owned).to_vec();
        let told = |at| with_words_at(&words, at).and_then(|it| it.explain("up"));
        assert_eq!((told(2), told(1)), (Some("Create and start them"), None));
        assert_eq!(command("/usr/bin/uptime").and_then(|it| it.ends), Some(0));
        assert_eq!(command("service").map(|it| it.at), Some(2));
        assert!(command("cat").is_some_and(|it| it.takes_files));
    }
}
