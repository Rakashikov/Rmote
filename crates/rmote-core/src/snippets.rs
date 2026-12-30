//! Commands with a name, for use again. Parts of them can be left open: `{{port}}`, or
//! `{{port=80}}` with a value that is there already, and `{{!options}}` goes in as it is.

use std::{
    collections::HashSet,
    hash::{BuildHasher as _, DefaultHasher, Hash as _, Hasher as _, RandomState},
};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{StoreError, Stored};

/// Where a snippet is of use.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Where {
    #[default]
    Everywhere,
    /// On the servers of this folder.
    Folder(String),
    Host(u64),
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Snippet {
    /// 0 until it is kept.
    pub id: u64,
    pub name: String,
    pub command: String,
    pub note: String,
    pub place: Where,
    /// Before it is run.
    pub asks: bool,
}

impl Snippet {
    /// Another window may add one at the same moment, so it is no count.
    pub fn new_id() -> u64 {
        // JSON of other programs keeps no more bits.
        (RandomState::new().hash_one(0_u8) >> 11).max(1)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "Read")]
pub struct Snippets {
    snippets: Vec<Snippet>,
}

#[derive(Deserialize)]
struct Read {
    snippets: Vec<Snippet>,
}

/// Somebody may have written the file by hand, or copied an exported one. Whoever reads it again
/// must come to the same numbers.
impl From<Read> for Snippets {
    fn from(read: Read) -> Self {
        let mut taken = HashSet::new();
        let mut snippets = read.snippets;
        for (ix, one) in snippets.iter_mut().enumerate() {
            if one.id == 0 || !taken.insert(one.id) {
                let hash = |salt: u64| {
                    let mut hasher = DefaultHasher::new();
                    (salt, ix, &one.name, &one.command).hash(&mut hasher);
                    (hasher.finish() >> 11).max(1)
                };
                if let Some(id) = (0..).map(hash).find(|id| taken.insert(*id)) {
                    one.id = id;
                }
            }
        }
        Self { snippets }
    }
}

/// A few that are of use to everybody.
impl Default for Snippets {
    fn default() -> Self {
        let ready = [
            ("Free space", "df -h", "How full every disk is"),
            (
                "What takes the room",
                "du -xhd1 {{folder=.}} 2>/dev/null | sort -rh | head -n {{rows=20}}",
                "The largest folders first",
            ),
            (
                "Who holds a port",
                "sudo ss -ltnp 'sport = :{{port=80}}'",
                "The program that listens there",
            ),
            (
                "Follow the log of a service",
                "journalctl -u {{service=nginx}} -n {{lines=100}} -f",
                "Ctrl+C ends it",
            ),
            (
                "Follow a file",
                "tail -n {{lines=100}} -F {{file=/var/log/syslog}}",
                "Goes on when the file is begun anew",
            ),
            (
                "Restart a service",
                "sudo systemctl restart {{service=nginx}}",
                "It is away for a moment",
            ),
            (
                "What did not start",
                "systemctl --failed",
                "Services that have failed",
            ),
            (
                "Find text in files",
                "grep -rnI -- {{text}} {{folder=.}}",
                "With the file and the line",
            ),
            (
                "Containers",
                r"docker ps --format 'table {{.Names}}\t{{.Status}}\t{{.Ports}}'",
                "What runs in Docker",
            ),
            (
                "Follow the log of a container",
                "docker logs -f --tail {{lines=100}} {{container}}",
                "Ctrl+C ends it",
            ),
        ];
        let snippets = (1..).zip(ready).map(|(id, (name, command, note))| Snippet {
            id,
            name: name.to_owned(),
            command: command.to_owned(),
            note: note.to_owned(),
            place: Where::Everywhere,
            asks: command.contains("restart"),
        });
        Self {
            snippets: snippets.collect(),
        }
    }
}

impl Stored for Snippets {
    const VERSION: u32 = 1;
}

impl Snippets {
    pub fn all(&self) -> &[Snippet] {
        &self.snippets
    }

    pub fn get(&self, id: u64) -> Option<&Snippet> {
        self.snippets.iter().find(|one| one.id == id)
    }

    /// Those that are of use on a server.
    pub fn for_place(&self, folder: Option<&str>, host: Option<u64>) -> Vec<&Snippet> {
        let fits = |one: &&Snippet| match &one.place {
            Where::Everywhere => true,
            Where::Folder(name) => folder == Some(name),
            Where::Host(id) => host == Some(*id),
        };
        self.snippets.iter().filter(fits).collect()
    }

    /// Changes one, or adds it when there is none with this number. Returns the number.
    pub fn put(&mut self, mut snippet: Snippet) -> u64 {
        if snippet.id == 0 {
            snippet.id = Snippet::new_id();
        }
        let id = snippet.id;
        match self.snippets.iter_mut().find(|one| one.id == id) {
            Some(old) => *old = snippet,
            None => self.snippets.push(snippet),
        }
        id
    }

    pub fn remove(&mut self, id: u64) {
        self.snippets.retain(|one| one.id != id);
    }

    /// Those that are not here yet. Says how many that were.
    pub fn add(&mut self, others: Vec<Snippet>) -> usize {
        let before = self.snippets.len();
        for other in others {
            let is_same = |one: &Snippet| one.name == other.name && one.command == other.command;
            if !self.snippets.iter().any(is_same) {
                self.put(Snippet { id: 0, ..other });
            }
        }
        self.snippets.len() - before
    }

    /// The text of a file for others.
    pub fn export(&self) -> String {
        let snippets = self.snippets.iter().map(|one| Snippet {
            id: 0,
            // Another computer has other numbers.
            place: match &one.place {
                Where::Host(_) => Where::Everywhere,
                place => place.clone(),
            },
            ..one.clone()
        });
        let snippets: Vec<_> = snippets.collect();
        let file = serde_json::json!({ "version": Self::VERSION, "snippets": snippets });
        format!("{file:#}\n")
    }
}

/// Reads what `export` has written.
pub fn import(text: &str) -> Result<Vec<Snippet>, StoreError> {
    let text = text.trim_start_matches('\u{feff}');
    let value: Value = serde_json::from_str(text).map_err(|_| StoreError::Broken)?;
    match value.get("version").and_then(Value::as_u64) {
        Some(version) if version > Snippets::VERSION.into() => return Err(StoreError::TooNew),
        Some(_) => {}
        None => return Err(StoreError::Broken),
    }
    let read: Snippets = serde_json::from_value(value).map_err(|_| StoreError::Broken)?;
    let is_whole = |one: &Snippet| !one.name.trim().is_empty() && !one.command.trim().is_empty();
    let whole = read.snippets.into_iter().filter(is_whole);
    let whole = whole.map(|mut one| {
        if let Where::Host(_) = one.place {
            one.place = Where::Everywhere;
        }
        one
    });
    Ok(whole.collect())
}

/// A part that is left open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Field {
    pub name: String,
    /// What it is without an answer.
    pub value: String,
    pub is_raw: bool,
}

enum Part<'a> {
    Text(&'a str),
    Field(Field),
}

fn parts(command: &str) -> Vec<Part<'_>> {
    let mut parts = Vec::new();
    let (mut rest, mut from) = (command, 0);
    while let Some(start) = rest[from..].find("{{").map(|at| from + at) {
        let inside = &rest[start + 2..];
        let field = inside
            .find("}}")
            .and_then(|end| Some((read_field(&inside[..end])?, start + 2 + end + 2)));
        if let Some((field, end)) = field {
            parts.push(Part::Text(&rest[..start]));
            parts.push(Part::Field(field));
            (rest, from) = (&rest[end..], 0);
        } else {
            // Of `{{{` the last two may still begin one.
            from = start + 1;
        }
    }
    parts.push(Part::Text(rest));
    parts
}

/// `None` for what belongs to another program: `{{.Names}}`, `{{end}}`.
fn read_field(inside: &str) -> Option<Field> {
    let (is_raw, inside) = match inside.strip_prefix('!') {
        Some(inside) => (true, inside),
        None => (false, inside),
    };
    let (name, value) = inside.split_once('=').unwrap_or((inside, ""));
    let is_letter = |letter: char| letter.is_alphanumeric() || "_- ".contains(letter);
    let is_name = name.starts_with(char::is_alphabetic)
        && name.chars().all(is_letter)
        && !name.ends_with(' ')
        && !matches!(name, "end" | "else")
        && !value.contains(['{', '\n']);
    is_name.then(|| Field {
        name: name.to_owned(),
        value: value.to_owned(),
        is_raw,
    })
}

/// What has to be filled in, each only once.
pub fn fields(command: &str) -> Vec<Field> {
    let mut fields: Vec<Field> = Vec::new();
    for part in parts(command) {
        let Part::Field(field) = part else { continue };
        match fields.iter_mut().find(|one| one.name == field.name) {
            Some(known) if known.value.is_empty() => known.value = field.value,
            Some(_) => {}
            None => fields.push(field),
        }
    }
    fields
}

/// The command with these values, in pieces: the text, and whether it comes from a field. Or the name
/// of a field that stands where its value could not be kept in one word.
pub fn fill(command: &str, values: &[(String, String)]) -> Result<Vec<(String, bool)>, String> {
    let known = fields(command);
    let mut quotes = Quotes::new(command);
    let mut pieces = Vec::new();
    for part in parts(command) {
        let (text, is_value) = match part {
            Part::Text(text) => {
                quotes.read(text);
                (text.to_owned(), false)
            }
            Part::Field(field) => {
                let given = values.iter().find(|(name, _)| *name == field.name);
                let usual = known.iter().find(|one| one.name == field.name);
                let value = given
                    .map(|(_, value)| value.as_str())
                    .or(usual.map(|one| one.value.as_str()))
                    .unwrap_or_default();
                let text = if field.is_raw {
                    quotes.read(value);
                    value.to_owned()
                } else {
                    quotes.word(value).ok_or(field.name)?
                };
                (text, true)
            }
        };
        if !text.is_empty() {
            pieces.push((text, is_value));
        }
    }
    Ok(pieces)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Quote {
    None,
    Single,
    Double,
    /// `$'…'`, where a backslash means something.
    Dollar,
}

/// Follows which quotes are open in a command, as a shell would. Where it can not be sure it says so.
struct Quotes {
    /// One for each `$(`, `"${` or backtick that is open.
    open: Vec<(Quote, char)>,
    is_escaped: bool,
    is_comment: bool,
    before: char,
    /// How many `<` came last.
    arrows: usize,
    /// Something was there that is not followed.
    is_lost: bool,
}

impl Quotes {
    fn new(command: &str) -> Self {
        // The brackets of `case` are closed without having been opened.
        let mut words = command.split(|letter: char| !letter.is_alphanumeric());
        Self {
            open: vec![(Quote::None, '\0')],
            is_escaped: false,
            is_comment: false,
            before: '\n',
            arrows: 0,
            is_lost: command.contains("$(") && words.any(|word| word == "case"),
        }
    }

    fn now(&self) -> (Quote, char) {
        self.open.last().copied().unwrap_or((Quote::None, '\0'))
    }

    fn set(&mut self, quote: Quote) {
        if let Some(last) = self.open.last_mut() {
            last.0 = quote;
        }
    }

    fn is_in_backticks(&self) -> bool {
        self.open.iter().any(|one| one.1 == '`')
    }

    fn read(&mut self, text: &str) {
        for letter in text.chars() {
            self.step(letter);
        }
    }

    fn step(&mut self, letter: char) {
        let before = std::mem::replace(&mut self.before, letter);
        if self.is_comment {
            // Not every shell knows comments where one types.
            self.is_lost |= "'\"`\\()".contains(letter);
            self.is_comment = letter != '\n';
            return;
        }
        if std::mem::take(&mut self.is_escaped) {
            self.before = 'x';
            self.is_lost |= self.is_in_backticks() && matches!(letter, '`' | '"');
            return;
        }
        let (quote, closer) = self.now();
        if letter == '<' && quote == Quote::None {
            self.arrows += 1;
        } else if std::mem::take(&mut self.arrows) == 2 {
            // The text that follows has rules of its own.
            self.is_lost = true;
        }
        match (letter, quote) {
            ('`', Quote::None) if closer == '`' => {
                self.open.pop();
            }
            // It ends them, whatever is open inside.
            ('`', _) if self.is_in_backticks() => self.is_lost = true,
            ('\'', Quote::Single | Quote::Dollar) => self.set(Quote::None),
            (_, Quote::Single) => {}
            ('\\', _) => self.is_escaped = true,
            (_, Quote::Dollar) => {}
            ('\'' | '"', Quote::Double) if closer == '}' => self.is_lost = true,
            ('}', Quote::Double) if closer == '}' => {
                self.open.pop();
            }
            ('"', Quote::Double) => self.set(Quote::None),
            ('{', Quote::Double) if before == '$' => self.open.push((Quote::Double, '}')),
            ('\'', Quote::None) if before == '$' => self.set(Quote::Dollar),
            ('\'', Quote::None) => self.set(Quote::Single),
            ('"', Quote::None) => self.set(Quote::Double),
            (')', Quote::None) if closer == ')' => {
                self.open.pop();
            }
            ('(', Quote::None) => self.open.push((Quote::None, ')')),
            ('(', Quote::Double) if before == '$' => self.open.push((Quote::None, ')')),
            ('`', _) => self.open.push((Quote::None, '`')),
            ('#', Quote::None) if before.is_whitespace() || ";&|()`".contains(before) => {
                self.is_comment = true;
            }
            // `$$` is a number, and begins nothing.
            ('$', _) if before == '$' => self.before = 'x',
            _ => {}
        }
    }

    /// One word, whatever is in it, at this place of the command. `None` where that can not be.
    fn word(&mut self, value: &str) -> Option<String> {
        let is_plain = |letter: char| letter.is_alphanumeric() || "_-./:@%+,=".contains(letter);
        let is_safe = |text: &str| !text.is_empty() && text.chars().all(is_plain);
        let before = std::mem::replace(&mut self.before, 'x');
        let (quote, closer) = self.now();
        let can_quote = !std::mem::take(&mut self.is_escaped)
            && !self.is_comment
            && !self.is_lost
            && std::mem::take(&mut self.arrows) != 2
            && closer != '}'
            && !(quote == Quote::None && before == '$')
            && !(self.is_in_backticks() && value.contains(['`', '\\']));
        if !can_quote {
            return (value.is_empty() || is_safe(value)).then(|| value.to_owned());
        }
        let inner = value.replace('\'', r"'\''");
        Some(match quote {
            Quote::Single => inner,
            _ if is_safe(value) || value == "~" && quote == Quote::None => value.to_owned(),
            // `!`, `$` and `\` mean something in these, so the value stands in others between them.
            Quote::Double | Quote::Dollar if value.is_empty() => String::new(),
            Quote::Double => format!("\"'{inner}'\""),
            Quote::Dollar => format!("''{inner}'$'"),
            // Only without quotes it is the home folder.
            Quote::None => match value.strip_prefix("~/") {
                Some("") => "~/".to_owned(),
                Some(rest) if is_safe(rest) => value.to_owned(),
                Some(rest) => format!("~/'{}'", rest.replace('\'', r"'\''")),
                None => format!("'{inner}'"),
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filled(command: &str, values: &[(&str, &str)]) -> String {
        let values = values
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()));
        let values: Vec<_> = values.collect();
        fill(command, &values)
            .unwrap()
            .into_iter()
            .map(|(text, _)| text)
            .collect()
    }

    fn named(command: &str) -> Vec<(String, String)> {
        let fields = fields(command).into_iter();
        fields.map(|field| (field.name, field.value)).collect()
    }

    #[test]
    fn fields_are_found_once_and_in_order() {
        let found = named("x {{b}} {{a=1}} {{b=2}} {{a=3}} {{базa=ы}} {{{c}}}");
        let found: Vec<_> = found
            .iter()
            .map(|(a, b)| (a.as_str(), b.as_str()))
            .collect();
        assert_eq!(found, [("b", "2"), ("a", "1"), ("базa", "ы"), ("c", "")]);
        assert!(fields("{{!more}}")[0].is_raw);
        assert_eq!(named("{{unfinished"), []);
        assert_eq!(filled("a {{b}} {{b=2}}", &[]), "a 2 2");
        assert_eq!(filled("{ {{c}} }", &[("c", "x")]), "{ x }");
    }

    #[test]
    fn docker_formats_are_no_fields() {
        for command in [
            "docker ps --format '{{.Names}}'",
            "{{json .}} {{ .ID }}",
            "{{range .Mounts}}{{.Source}}{{end}}",
        ] {
            assert_eq!(named(command), [], "{command}");
            assert_eq!(filled(command, &[]), command);
        }
    }

    #[test]
    fn values_are_quoted_when_they_must_be() {
        let put = |value: &str| filled("cat {{a}}", &[("a", value)]);
        assert_eq!(put("/etc/nginx/a-b_1.conf"), "cat /etc/nginx/a-b_1.conf");
        assert_eq!(put("my file"), "cat 'my file'");
        assert_eq!(put(""), "cat ''");
        assert_eq!(put("~/my file"), "cat ~/'my file'");
        assert_eq!(put("~/notes"), "cat ~/notes");
        assert_eq!(put("*"), "cat '*'");
        assert_eq!(put("файл"), "cat файл");
    }

    #[test]
    fn a_field_where_nothing_can_be_quoted_takes_plain_words_only() {
        for (command, value) in [
            ("echo `echo {{a}}`", "x`; reboot; `"),
            ("echo `echo {{a}}`", r"x\"),
            ("echo `echo '{{a}}'`", "x`; reboot; `"),
            ("echo `echo '` {{a}}'`", "x; reboot"),
            (r"echo \{{a}}", "x; reboot; #"),
            (r#"echo "\{{a}}""#, "x y"),
            ("echo ${{a}}", r"\'; reboot; #"),
            ("# don't\necho {{a}}", "x; reboot"),
            ("# {{a}}", "x\nreboot"),
            ("cat <<END\n{{a}}\nEND", "$(reboot)"),
            ("cat <<{{a}}\nEND", "x y"),
            (r#"echo "${x:-"{{a}}"}""#, "$(reboot)"),
            (r#"echo "${x:-{{a}} }""#, "$(reboot)"),
            (r#"echo "$(case x in x) echo {{a}};; esac)""#, "$(reboot)"),
        ] {
            let put = |value: &str| fill(command, &[("a".to_owned(), value.to_owned())]);
            assert_eq!(put(value), Err("a".to_owned()), "{command}");
            assert_eq!(
                filled(command, &[("a", "8-0")]),
                command.replace("{{a}}", "8-0")
            );
            assert!(put("").is_ok(), "{command}");
        }
        let put = |command: &str| filled(command, &[("a", "x; reboot")]);
        assert_eq!(put(r"echo $'it\'s {{a}}'"), r"echo $'it\'s ''x; reboot'$''");
        assert_eq!(
            put("# all of it\necho {{a}}"),
            "# all of it\necho 'x; reboot'"
        );
        assert_eq!(put("cat <<<{{a}}"), "cat <<<'x; reboot'");
        assert_eq!(put("echo $${{a}}"), "echo $$'x; reboot'");
        assert_eq!(put("echo a#b' {{a}}'"), "echo a#b' x; reboot'");
        assert_eq!(
            put(r#"echo "${HOME}/{{a}}""#),
            r#"echo "${HOME}/"'x; reboot'"""#
        );
    }

    #[test]
    fn snippets_without_a_number_get_one_of_their_own() {
        let text = r#"{"snippets":[{"name":"a","command":"x"},{"name":"b","command":"x"},
            {"name":"b","command":"x"},{"id":7,"name":"c"},{"id":7,"name":"d"}]}"#;
        let read = || serde_json::from_str::<Snippets>(text).unwrap();
        let mut snippets = read();
        assert_eq!(
            snippets,
            read(),
            "the window and the file name the same one"
        );
        assert_eq!(snippets.all()[3].id, 7);
        let ids: std::collections::HashSet<_> = snippets.all().iter().map(|one| one.id).collect();
        assert_eq!(ids.len(), 5);
        assert!(!ids.contains(&0));
        snippets.remove(snippets.all()[0].id);
        assert_eq!(snippets.all().len(), 4);
    }

    #[test]
    fn a_value_can_not_leave_its_quotes() {
        let bad = "'; rm -rf ~; '";
        let put = |command: &str| filled(command, &[("a", bad)]);
        let whole = r"'\''; rm -rf ~; '\''";
        assert_eq!(put("cat {{a}}"), format!("cat '{whole}'"));
        assert_eq!(put("cat 'x {{a}} y'"), format!("cat 'x {whole} y'"));
        assert_eq!(
            put("cat \"x {{a}} y\""),
            format!("cat \"x \"'{whole}'\" y\"")
        );
        assert_eq!(put("echo \\' {{a}}"), format!("echo \\' '{whole}'"));
        // The quotes begin anew inside.
        assert_eq!(
            put("echo \"$(cat {{a}})\""),
            format!("echo \"$(cat '{whole}')\"")
        );
        assert_eq!(
            put("echo \"`cat {{a}}`\""),
            format!("echo \"`cat '{whole}'`\"")
        );
        assert_eq!(
            put("echo \"$(cat x) {{a}}\""),
            format!("echo \"$(cat x) \"'{whole}'\"\"")
        );
        let lines = filled("echo {{a}}", &[("a", "1\nreboot")]);
        assert_eq!(lines, "echo '1\nreboot'");
        let home = filled("echo \"{{a}}\"", &[("a", "$HOME!!")]);
        assert_eq!(home, "echo \"\"'$HOME!!'\"\"");
    }

    #[test]
    fn a_raw_field_goes_in_as_it_is() {
        assert_eq!(filled("ls {{!how=-la}} x", &[]), "ls -la x");
        assert_eq!(
            filled("ls {{!how}} x", &[("how", "-l | sort")]),
            "ls -l | sort x"
        );
    }

    #[test]
    fn a_value_that_looks_like_a_field_stays_a_value() {
        let values = [("a", "{{b}}"), ("b", "x")];
        assert_eq!(filled("{{a}} {{b}}", &values), "'{{b}}' x");
        let pieces = fill("cat {{a}}!", &[("a".to_owned(), "x".to_owned())]);
        let wanted = [("cat ", false), ("x", true), ("!", false)];
        assert_eq!(
            pieces,
            Ok(Vec::from(
                wanted.map(|(text, is_value)| (text.to_owned(), is_value))
            ))
        );
    }

    #[test]
    fn they_are_seen_where_they_belong() {
        let mut all = Snippets {
            snippets: Vec::new(),
        };
        for (name, place) in [
            ("all", Where::Everywhere),
            ("folder", Where::Folder("Production".to_owned())),
            ("host", Where::Host(7)),
        ] {
            let name = name.to_owned();
            all.put(Snippet {
                name,
                place,
                ..Snippet::default()
            });
        }
        let seen = |folder, host| -> Vec<_> {
            let seen = all.for_place(folder, host).into_iter();
            seen.map(|one| one.name.as_str()).collect()
        };
        assert_eq!(seen(None, None), ["all"]);
        assert_eq!(seen(Some("Production"), Some(1)), ["all", "folder"]);
        assert_eq!(seen(Some("Test"), Some(7)), ["all", "host"]);
    }

    #[test]
    fn one_is_changed_and_removed_by_its_number() {
        let mut all = Snippets::default();
        let count = all.all().len();
        let id = all.put(Snippet {
            name: "x".to_owned(),
            ..Snippet::default()
        });
        assert_eq!(
            all.put(Snippet {
                id,
                name: "y".to_owned(),
                ..Snippet::default()
            }),
            id
        );
        assert_eq!(all.all().len(), count + 1);
        assert_eq!(all.get(id).unwrap().name, "y");
        all.remove(id);
        assert_eq!(all.get(id), None);
    }

    #[test]
    fn what_was_exported_comes_back() {
        let mut all = Snippets::default();
        let place = Where::Host(7);
        all.put(Snippet {
            name: "x".to_owned(),
            command: "y".to_owned(),
            place,
            ..Snippet::default()
        });
        let read = import(&format!("\u{feff}{}", all.export())).unwrap();
        assert_eq!(read.len(), all.all().len());
        assert_eq!(read.last().unwrap().place, Where::Everywhere);
        assert_eq!(all.clone().add(read.clone()), 0, "they are here already");
        let mut empty = Snippets {
            snippets: Vec::new(),
        };
        assert_eq!(empty.add(read), all.all().len());
        assert_eq!(empty.all()[0].name, all.all()[0].name);
        assert!(matches!(import("[]"), Err(StoreError::Broken)));
        assert!(matches!(
            import("{\"version\": 99}"),
            Err(StoreError::TooNew)
        ));
        assert_eq!(
            import(r#"{"version": 1, "snippets": [{"name": " "}]}"#).unwrap(),
            []
        );
    }

    #[test]
    fn the_ready_ones_are_sound() {
        let all = Snippets::default();
        assert_eq!(all.all().len(), 10);
        for one in all.all() {
            for field in fields(&one.command) {
                assert!(!field.is_raw, "{}", one.name);
            }
        }
        let port = &all.all()[2].command;
        assert_eq!(filled(port, &[]), "sudo ss -ltnp 'sport = :80'");
        assert_eq!(fields(&all.all()[8].command), []);
    }

    #[test]
    fn an_emptied_list_stays_empty() {
        let folder = tempfile::tempdir().unwrap();
        let store = crate::Store::<Snippets>::new(folder.path().join("snippets.json"));
        assert_eq!(store.read().unwrap(), Snippets::default());
        let ids: Vec<_> = Snippets::default().all().iter().map(|one| one.id).collect();
        store
            .change(|all| ids.iter().for_each(|id| all.remove(*id)))
            .unwrap();
        assert_eq!(store.read().unwrap().all(), []);
    }
}
