//! Tells the server who the user is, with as few questions as possible.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use russh::{
    MethodKind, MethodSet, SendError, Signer,
    client::{AuthResult, KeyboardInteractiveAuthResponse as Reply},
    keys::{
        self, HashAlg, PrivateKey, PrivateKeyWithHashAlg, PublicKey,
        agent::{
            AgentIdentity,
            client::{AgentClient, AgentStream},
        },
        load_public_key, load_secret_key,
    },
};
use tokio::time::timeout;

use crate::{
    Agent, Answer, Entry, Prompt, Question, Secret, Way, With,
    secrets::Kept,
    session::{Server, Stop, Worker, aside},
};

/// Servers end the connection after about six wrong tries, and the password needs some of them.
const KEYS: usize = 4;
/// So many of them are left for the files, however many keys the agent has.
const FILES: usize = 3;
/// Wrong passphrases before a key is passed over, as with ssh.
const PASSPHRASES: usize = 3;
const AGENT: Duration = Duration::from_secs(3);
const WINDOWS_AGENT: &str = r"\\.\pipe\openssh-ssh-agent";
/// Letters of a text of the server that are shown.
const TEXT: usize = 2_000;

type AnyAgent = AgentClient<Box<dyn AgentStream + Send + Unpin>>;

enum Candidate {
    InAgent(PublicKey),
    /// The key is unknown when the file does not tell it without the passphrase.
    File(PathBuf, Option<PublicKey>),
}

impl Worker {
    pub(crate) async fn sign_in(&mut self, server: &mut Server) -> Result<(), Stop> {
        self.me.secrets.begin();
        if let Way::Key(file) = &self.me.way {
            let file = file.clone();
            let is_there = aside(move || Ok(file.is_file()));
            if !self.unless_closed(is_there).await?.unwrap_or(false) {
                return Err(self.no_key("There is no key"));
            }
        }
        let user = self.who(Some(server)).await?;
        self.me.user.clone_from(&user);
        let asked = server.authenticate_none(&user);
        let asked = self.unless_closed(asked).await?;
        let mut accepted = match asked.map_err(|error| Stop::Failed(self.words(&error)))? {
            AuthResult::Success => return Ok(()),
            AuthResult::Failure {
                remaining_methods, ..
            } => remaining_methods,
        };
        // With a key as the only way a password is asked for when the server wants both.
        let is_key_enough = matches!(self.me.way, Way::Key(_) | Way::Agent);
        let mut may_ask = !is_key_enough;
        let only_keys = accepted.len() == 1 || is_key_enough;
        let (mut agent, mut keys, has_more) = if accepted.contains(&MethodKind::PublicKey) {
            self.candidates(only_keys).await?
        } else {
            (None, Vec::new().into_iter(), false)
        };
        let mut has_prompts = true;
        let (mut answers, mut passwords) = (0, 0);
        loop {
            let result = if accepted.contains(&MethodKind::PublicKey)
                && let Some(key) = keys.next()
            {
                match self.try_key(server, key, agent.as_mut()).await? {
                    Some(result) => result,
                    None => continue,
                }
            } else if may_ask && accepted.contains(&MethodKind::KeyboardInteractive) && has_prompts
            {
                let (result, was_asked) = self.try_prompts(server, answers > 0).await?;
                answers += 1;
                has_prompts = was_asked;
                result
            } else if may_ask && accepted.contains(&MethodKind::Password) {
                let password = self.password(Some(server), answers + passwords > 0).await?;
                passwords += 1;
                let trying = server.authenticate_password(&user, password.text());
                let tried = self.unless_closed(trying).await?;
                tried.map_err(|error| Stop::Refused(self.words(&error)))?
            } else if has_more && !server.is_closed() {
                // This server has seen enough of them for one connection.
                self.me.passed += KEYS;
                return Err(Stop::Again);
            } else if may_ask || server.is_closed() || !accepted.contains(&MethodKind::PublicKey) {
                return Err(self.no_way_in(server, &accepted));
            } else {
                let host = &self.me.address.host;
                return Err(match self.me.way {
                    Way::Agent => {
                        Stop::Refused(format!("{host} does not accept a key of the agent"))
                    }
                    _ => self.no_key(&format!("{host} does not accept the key")),
                });
            };
            match result {
                AuthResult::Success => return Ok(()),
                AuthResult::Failure {
                    remaining_methods,
                    partial_success,
                } => {
                    if server.is_closed() || remaining_methods.is_empty() {
                        return Err(self.no_way_in(server, &remaining_methods));
                    }
                    self.me.given = None;
                    if partial_success {
                        // The next step is a new question, not a wrong answer.
                        (answers, passwords, has_prompts) = (0, 0, true);
                        may_ask = true;
                        self.me.secrets.was_right();
                    } else {
                        self.me.secrets.was_wrong();
                    }
                    accepted = remaining_methods;
                }
            }
        }
    }

    /// Asks only when neither the server in the list nor a credential tells it.
    pub(crate) async fn who(&mut self, server: Option<&Server>) -> Result<String, Stop> {
        let known = self.me.credential.as_ref().map(|one| one.user.clone());
        let known = known
            .or(self.me.address.user.clone())
            .or(self.me.typed.clone());
        if let Some(user) = known {
            return Ok(user);
        }
        let (vault, address) = (self.settings.vault.clone(), self.me.address.clone());
        let looking = aside(move || {
            let list = vault.rules().map_err(std::io::Error::other)?;
            Ok(list.names_at(&address))
        });
        let kept = self.unless_closed(looking).await?.unwrap_or_default();
        let mut names: Vec<String> = Vec::new();
        let own = kept.is_empty().then(|| self.me.address.user_name());
        for name in self
            .me
            .last
            .clone()
            .into_iter()
            .chain(kept.clone())
            .chain(own)
        {
            if !names.contains(&name) {
                names.push(name);
            }
        }
        loop {
            let question = Question::User {
                names: names.clone(),
                kept: kept.clone(),
            };
            let Answer::User(user) = self.ask_beside(server, question).await? else {
                return Err(Stop::Closed);
            };
            self.me.given = None;
            let user = user.trim();
            if !user.is_empty() {
                self.me.typed = Some(user.to_owned());
                return Ok(user.to_owned());
            }
        }
    }

    /// Whether the vault can be read now.
    async fn open_vault(&mut self, server: Option<&Server>) -> Result<bool, Stop> {
        let mut is_again = false;
        loop {
            let question = Question::Unlock { is_again };
            let Answer::Secret(master) = self.ask_beside(server, question).await? else {
                return Err(Stop::Closed);
            };
            self.me.given = None;
            let (vault, is_empty) = (self.settings.vault.clone(), master.text().is_empty());
            let trying = aside(move || {
                // Another tab may have been faster.
                let is_open = !vault.is_locked().map_err(std::io::Error::other)?;
                Ok(is_open || !is_empty && vault.unlock(&master).unwrap_or(false))
            });
            if self.unless_closed(trying).await?.unwrap_or(false) {
                return Ok(true);
            }
            if is_empty {
                return Ok(false);
            }
            is_again = true;
        }
    }

    fn no_key(&self, what: &str) -> Stop {
        Stop::Refused(match &self.me.way {
            Way::Key(file) => format!("{what} {}", file.display()),
            _ => what.to_owned(),
        })
    }

    /// Asks only when nobody has told it before.
    pub(crate) async fn password(
        &mut self,
        server: Option<&Server>,
        is_again: bool,
    ) -> Result<Secret, Stop> {
        let entry = match &self.me.credential {
            Some(one) if one.with == With::Password => Entry::Credential(one.id),
            _ => Entry::password_of(&self.me.user, &self.me.address),
        };
        let was_kept = self.me.secrets.is_wrong(&entry);
        let question = Question::Password {
            user: self.me.user.clone(),
            is_again: is_again && !was_kept,
            was_kept,
            is_free: self.me.typed.is_some(),
            said: self.me.refusal.take().filter(|_| is_again),
        };
        self.secret(server, &entry, question).await
    }

    pub(crate) async fn secret(
        &mut self,
        server: Option<&Server>,
        entry: &Entry,
        question: Question,
    ) -> Result<Secret, Stop> {
        while !self.has_late(&question) {
            let goes_out = !matches!(question, Question::Passphrase { .. });
            match self.me.secrets.kept(entry, goes_out).await {
                Kept::Yes(secret) => {
                    self.me.given = None;
                    return Ok(secret);
                }
                Kept::Locked => {
                    if !self.open_vault(server).await? {
                        self.me.secrets.stay_locked();
                    }
                }
                Kept::No => break,
            }
        }
        let secret = match self.ask_beside(server, question).await? {
            Answer::Secret(secret) => secret,
            Answer::Else if self.me.typed.is_some() => {
                // Servers do not like another name in the same connection.
                self.me.last = self.me.typed.take();
                self.me.passed = 0;
                self.me.given = None;
                return Err(Stop::Again);
            }
            _ => return Err(Stop::Closed),
        };
        self.me.secrets.uses(entry, &secret, true);
        Ok(secret)
    }

    fn no_way_in(&self, server: &Server, accepted: &MethodSet) -> Stop {
        let host = &self.me.address.host;
        let ways: Vec<&str> = accepted.iter().map(Into::into).collect();
        Stop::Refused(if server.is_closed() || ways.is_empty() {
            format!("{host} did not let {} in", self.me.user)
        } else {
            let ways = ways.join(", ");
            format!(
                "{host} does not let {} in. It accepts only: {ways}",
                self.me.user
            )
        })
    }

    /// The keys to try in this connection, those that need no passphrase first, and whether there
    /// are more. With `only_keys` nothing else can help, so all of them get their turn.
    async fn candidates(
        &mut self,
        only_keys: bool,
    ) -> Result<(Option<AnyAgent>, std::vec::IntoIter<Candidate>, bool), Stop> {
        let agent = self.me.agent.clone();
        let agent = self.unless_closed(open_agent(agent)).await?;
        let (agent, held) = match agent {
            Some((agent, held)) => (Some(agent), held),
            None => (None, Vec::new()),
        };
        let paths = self.me.keys.clone();
        let files = aside(move || {
            let there = paths.into_iter().filter(|path| path.is_file());
            Ok(there
                .map(|path| {
                    let key = public_key(&path);
                    (path, key)
                })
                .collect::<Vec<_>>())
        });
        let files = self.unless_closed(files).await?.unwrap_or_default();
        let is_same = |one: &PublicKey, other: &PublicKey| one.key_data() == other.key_data();
        let is_held = |key: &Option<PublicKey>| {
            key.as_ref()
                .is_some_and(|key| held.iter().any(|one| is_same(one, key)))
        };
        let files: Vec<_> = files.into_iter().filter(|(_, key)| !is_held(key)).collect();
        let room = if only_keys {
            usize::MAX
        } else {
            KEYS - files.len().min(FILES)
        };
        let mut keys: Vec<_> = held
            .into_iter()
            .take(room)
            .map(Candidate::InAgent)
            .chain(
                files
                    .into_iter()
                    .map(|(path, key)| Candidate::File(path, key)),
            )
            .skip(self.me.passed)
            .collect();
        let has_more = only_keys && keys.len() > KEYS;
        keys.truncate(KEYS);
        Ok((agent, keys.into_iter(), has_more))
    }

    /// `None` when there was nothing to show to the server.
    async fn try_key(
        &mut self,
        server: &mut Server,
        key: Candidate,
        agent: Option<&mut AnyAgent>,
    ) -> Result<Option<AuthResult>, Stop> {
        let user = self.me.user.clone();
        match key {
            Candidate::InAgent(key) => {
                let Some(agent) = agent else {
                    return Ok(None);
                };
                let hash = self.hash(server, &key).await?;
                let trying = server.authenticate_publickey_with(&user, key, hash, agent);
                // An agent that does not want to is no reason to give up.
                Ok(self.unless_closed(trying).await?.ok())
            }
            Candidate::File(path, public) => {
                let Some(key) = self.unlock(server, path, public).await? else {
                    return Ok(None);
                };
                let hash = self.hash(server, key.public_key()).await?;
                let key = PrivateKeyWithHashAlg::new(Arc::new(key), hash);
                let trying = server.authenticate_publickey(&user, key);
                let tried = self.unless_closed(trying).await?;
                Ok(Some(
                    tried.map_err(|error| Stop::Refused(self.words(&error)))?,
                ))
            }
        }
    }

    /// That of the credential, if it has one for this key. Otherwise it belongs to the key itself.
    async fn passphrase_of(&mut self, path: &Path) -> Result<Entry, Stop> {
        let usual = Entry::Passphrase {
            file: path.to_owned(),
        };
        let Some(one) = &self.me.credential else {
            return Ok(usual);
        };
        if !matches!(&one.with, With::Key(file) if file == path) {
            return Ok(usual);
        }
        let (vault, own) = (self.settings.vault.clone(), Entry::Credential(one.id));
        let looking = aside(move || {
            let list = vault.rules().map_err(std::io::Error::other)?;
            Ok(list.entries().contains(&own).then_some(own))
        });
        let own = self.unless_closed(looking).await?.ok().flatten();
        Ok(own.unwrap_or(usual))
    }

    /// Reads a key, and asks for its passphrase only if the server would take the key.
    async fn unlock(
        &mut self,
        server: &mut Server,
        path: PathBuf,
        public: Option<PublicKey>,
    ) -> Result<Option<PrivateKey>, Stop> {
        match self.unless_closed(load(&path, None)).await? {
            Ok(key) => return Ok(Some(key)),
            Err(keys::Error::KeyIsEncrypted) => {}
            Err(_) if matches!(self.me.way, Way::Key(_)) => {
                return Err(self.no_key("RMote cannot read the key"));
            }
            Err(_) => return Ok(None),
        }
        if let Some(public) = public {
            let hash = self.hash(server, &public).await?;
            let mut curious = Curious::default();
            let user = self.me.user.clone();
            let trying = server.authenticate_publickey_with(&user, public, hash, &mut curious);
            let _ = self.unless_closed(trying).await?;
            if !curious.is_wanted {
                return Ok(None);
            }
        }
        let entry = self.passphrase_of(&path).await?;
        let mut tried = 0;
        while tried < PASSPHRASES {
            let was_wrong = self.me.secrets.is_wrong(&entry);
            let question = Question::Passphrase {
                file: path.clone(),
                is_again: tried > 0,
                was_kept: was_wrong && tried == 0,
            };
            let passphrase = self.secret(Some(server), &entry, question).await?;
            if passphrase.text().is_empty() {
                break;
            }
            if let Ok(key) = self.unless_closed(load(&path, Some(passphrase))).await? {
                self.me.secrets.was_right();
                return Ok(Some(key));
            }
            self.me.secrets.was_wrong();
            // One from the vault was not typed wrong.
            tried += usize::from(was_wrong == self.me.secrets.is_wrong(&entry));
        }
        self.me.secrets.was_wrong();
        // Forgotten. There may be another way in.
        self.me.given = None;
        Ok(None)
    }

    /// What an RSA key signs with. SHA-1 is not safe any more.
    async fn hash(&mut self, server: &Server, key: &PublicKey) -> Result<Option<HashAlg>, Stop> {
        if !key.algorithm().is_rsa() {
            return Ok(None);
        }
        let best = self.unless_closed(server.best_supported_rsa_hash()).await?;
        Ok(Some(
            best.ok().flatten().flatten().unwrap_or(HashAlg::Sha512),
        ))
    }

    /// Also tells whether the server asked for anything at all.
    async fn try_prompts(
        &mut self,
        server: &mut Server,
        is_again: bool,
    ) -> Result<(AuthResult, bool), Stop> {
        let user = self.me.user.clone();
        let starting = server.authenticate_keyboard_interactive_start(&user, None);
        let mut reply = self.unless_closed(starting).await?;
        let mut was_asked = false;
        // The last answer was a password, and nothing else came before it.
        let mut had_password = false;
        loop {
            if reply.is_ok() && !server.is_closed() {
                self.me.given = None;
            }
            let (name, text, prompts) =
                match reply.map_err(|error| Stop::Refused(self.words(&error)))? {
                    Reply::Success => return Ok((AuthResult::Success, was_asked)),
                    Reply::Failure {
                        remaining_methods,
                        partial_success,
                    } => {
                        let failure = AuthResult::Failure {
                            remaining_methods,
                            partial_success,
                        };
                        return Ok((failure, was_asked));
                    }
                    Reply::InfoRequest {
                        name,
                        instructions,
                        prompts,
                    } => (name, instructions, prompts),
                };
            let is_plain = harmless(&(name.clone() + &text)).trim().is_empty();
            let is_alone = is_plain && (!was_asked || had_password);
            let wants_it_again =
                |prompt: &russh::client::Prompt| !prompt.echo && wants_password(&prompt.prompt);
            if had_password && prompts.iter().any(wants_it_again) {
                // It does not say so, but the answer was wrong.
                self.me.secrets.was_wrong();
            }
            let answers = if prompts.is_empty() {
                Vec::new()
            } else if let [prompt] = &*prompts
                && is_alone
                && !prompt.echo
                && wants_password(&prompt.prompt)
            {
                // The usual password in other clothes, so the one in the vault fits.
                let is_again = is_again || had_password;
                (was_asked, had_password) = (true, true);
                vec![self.password(Some(server), is_again).await?]
            } else {
                (was_asked, had_password) = (true, false);
                let question = Question::Server {
                    name: harmless(&name),
                    text: harmless(&text),
                    prompts: prompts
                        .iter()
                        .map(|prompt| Prompt {
                            text: harmless(&prompt.prompt),
                            is_shown: prompt.echo,
                        })
                        .collect(),
                    is_again,
                };
                match self.ask_beside(Some(server), question).await? {
                    Answer::Secrets(answers) => answers,
                    Answer::Secret(secret) => vec![secret],
                    Answer::Trust | Answer::User(_) | Answer::Else | Answer::Cancel => {
                        return Err(Stop::Closed);
                    }
                }
            };
            let answers = answers.iter().map(|one| one.text().to_owned()).collect();
            let answering = server.authenticate_keyboard_interactive_respond(answers);
            reply = self.unless_closed(answering).await?;
        }
    }
}

/// Many servers ask for the password with a question of their own. A new one, or one that is used
/// once, is something else.
fn wants_password(prompt: &str) -> bool {
    let prompt = prompt.to_lowercase();
    let others = [
        "new", "old", "current", "again", "retype", "one-time", "one time", "otp", "code", "token",
    ];
    prompt.contains("password") && !others.iter().any(|other| prompt.contains(other))
}

/// Only finds out whether the server would take a key.
#[derive(Default)]
struct Curious {
    is_wanted: bool,
}

impl Signer for Curious {
    type Error = SendError;

    async fn auth_sign(
        &mut self,
        _: &AgentIdentity,
        _: Option<HashAlg>,
        _: Vec<u8>,
    ) -> Result<Vec<u8>, SendError> {
        self.is_wanted = true;
        Err(SendError {})
    }
}

/// `None` when there is none, or it does not answer.
async fn open_agent(agent: Agent) -> Option<(AnyAgent, Vec<PublicKey>)> {
    match agent {
        Agent::None => None,
        Agent::Pipe(pipe) => ask_agent(open_pipe(&pipe)).await,
        Agent::OfTheUser => match ask_agent(open_pipe(WINDOWS_AGENT)).await {
            Some(agent) => Some(agent),
            None => {
                ask_agent(async {
                    let agent = AgentClient::connect_pageant().await?;
                    Ok(agent.dynamic())
                })
                .await
            }
        },
    }
}

async fn open_pipe(pipe: &str) -> Result<AnyAgent, keys::Error> {
    Ok(AgentClient::connect_named_pipe(pipe).await?.dynamic())
}

/// Without keys it is as good as none.
async fn ask_agent(
    opening: impl Future<Output = Result<AnyAgent, keys::Error>>,
) -> Option<(AnyAgent, Vec<PublicKey>)> {
    let asking = async {
        let mut agent = opening.await.ok()?;
        let held = agent.request_identities().await.ok()?;
        let held: Vec<_> = held
            .into_iter()
            .filter_map(|one| match one {
                AgentIdentity::PublicKey { key, .. } => Some(key),
                AgentIdentity::Certificate { .. } => None,
            })
            .collect();
        (!held.is_empty()).then_some((agent, held))
    };
    timeout(AGENT, asking).await.ok().flatten()
}

/// The public half: from the file beside the key, or from the key, which may tell it though locked.
fn public_key(path: &Path) -> Option<PublicKey> {
    let mut beside = path.as_os_str().to_owned();
    beside.push(".pub");
    load_public_key(PathBuf::from(beside)).ok().or_else(|| {
        let text = std::fs::read_to_string(path).ok()?;
        let key = PrivateKey::from_openssh(text).ok()?;
        Some(key.public_key().clone())
    })
}

/// Unlocking is made slow on purpose.
async fn load(path: &Path, passphrase: Option<Secret>) -> Result<PrivateKey, keys::Error> {
    let path = path.to_owned();
    let loaded = aside(move || {
        let passphrase = passphrase.as_ref().map(Secret::text);
        Ok(load_secret_key(path, passphrase))
    });
    loaded.await.map_err(keys::Error::from).flatten()
}

/// The text of a stranger: without control characters, and without those that nobody sees or that
/// turn the direction around.
pub(crate) fn harmless(text: &str) -> String {
    let is_fine = |letter: &char| {
        let is_trick = matches!(
            letter,
            '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'
        );
        *letter == '\n' || !letter.is_control() && !is_trick
    };
    text.chars().filter(is_fine).take(TEXT).collect()
}
