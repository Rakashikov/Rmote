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
    Agent, Answer, Prompt, Question, Secret,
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
        let user = self.user.clone();
        let asked = server.authenticate_none(&user);
        let asked = self.unless_closed(asked).await?;
        let mut accepted = match asked.map_err(|error| Stop::Failed(self.words(&error)))? {
            AuthResult::Success => return Ok(()),
            AuthResult::Failure {
                remaining_methods, ..
            } => remaining_methods,
        };
        let only_keys = accepted.len() == 1;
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
            } else if accepted.contains(&MethodKind::KeyboardInteractive) && has_prompts {
                let (result, was_asked) = self.try_prompts(server, answers > 0).await?;
                answers += 1;
                has_prompts = was_asked;
                result
            } else if accepted.contains(&MethodKind::Password) {
                let question = Question::Password {
                    user: user.clone(),
                    is_again: passwords > 0,
                };
                passwords += 1;
                let Answer::Secret(password) = self.ask_beside(server, question).await? else {
                    return Err(Stop::Closed);
                };
                let trying = server.authenticate_password(&user, password.text());
                let tried = self.unless_closed(trying).await?;
                tried.map_err(|error| Stop::Refused(self.words(&error)))?
            } else if has_more && !server.is_closed() {
                // This server has seen enough of them for one connection.
                self.passed += KEYS;
                return Err(Stop::Again);
            } else {
                return Err(self.no_way_in(server, &accepted));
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
                    self.given = None;
                    if partial_success {
                        // The next step is a new question, not a wrong answer.
                        (answers, passwords, has_prompts) = (0, 0, true);
                    }
                    accepted = remaining_methods;
                }
            }
        }
    }

    fn no_way_in(&self, server: &Server, accepted: &MethodSet) -> Stop {
        let host = &self.address.host;
        let ways: Vec<&str> = accepted.iter().map(Into::into).collect();
        Stop::Refused(if server.is_closed() || ways.is_empty() {
            format!("{host} did not let {} in", self.user)
        } else {
            let ways = ways.join(", ");
            format!(
                "{host} does not let {} in. It accepts only: {ways}",
                self.user
            )
        })
    }

    /// The keys to try in this connection, those that need no passphrase first, and whether there
    /// are more. With `only_keys` nothing else can help, so all of them get their turn.
    async fn candidates(
        &mut self,
        only_keys: bool,
    ) -> Result<(Option<AnyAgent>, std::vec::IntoIter<Candidate>, bool), Stop> {
        let agent = self.settings.agent.clone();
        let agent = self.unless_closed(open_agent(agent)).await?;
        let (agent, held) = match agent {
            Some((agent, held)) => (Some(agent), held),
            None => (None, Vec::new()),
        };
        let paths = self.settings.keys.clone();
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
            .skip(self.passed)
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
        let user = self.user.clone();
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
            Err(_) => return Ok(None),
        }
        if let Some(public) = public {
            let hash = self.hash(server, &public).await?;
            let mut curious = Curious::default();
            let user = self.user.clone();
            let trying = server.authenticate_publickey_with(&user, public, hash, &mut curious);
            let _ = self.unless_closed(trying).await?;
            if !curious.is_wanted {
                return Ok(None);
            }
        }
        for tried in 0..PASSPHRASES {
            let question = Question::Passphrase {
                file: path.clone(),
                is_again: tried > 0,
            };
            let Answer::Secret(passphrase) = self.ask_beside(server, question).await? else {
                return Err(Stop::Closed);
            };
            if passphrase.text().is_empty() {
                break;
            }
            if let Ok(key) = self.unless_closed(load(&path, Some(passphrase))).await? {
                return Ok(Some(key));
            }
        }
        // Forgotten. There may be another way in.
        self.given = None;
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
        let user = self.user.clone();
        let starting = server.authenticate_keyboard_interactive_start(&user, None);
        let mut reply = self.unless_closed(starting).await?;
        let mut was_asked = false;
        loop {
            if reply.is_ok() && !server.is_closed() {
                self.given = None;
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
            let answers = if prompts.is_empty() {
                Vec::new()
            } else {
                was_asked = true;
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
                match self.ask_beside(server, question).await? {
                    Answer::Secrets(answers) => answers,
                    Answer::Secret(answer) => vec![answer],
                    Answer::Trust | Answer::Cancel => return Err(Stop::Closed),
                }
            };
            let answers = answers.iter().map(|one| one.text().to_owned()).collect();
            let answering = server.authenticate_keyboard_interactive_respond(answers);
            reply = self.unless_closed(answering).await?;
        }
    }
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
fn harmless(text: &str) -> String {
    let is_fine = |letter: &char| {
        let is_trick = matches!(
            letter,
            '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'
        );
        *letter == '\n' || !letter.is_control() && !is_trick
    };
    text.chars().filter(is_fine).take(TEXT).collect()
}
