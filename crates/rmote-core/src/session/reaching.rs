//! The way to a server, as far as its key.

use super::*;

pub(super) fn unreadable(error: &io::Error) -> String {
    format!("known_hosts cannot be read: {error}")
}

/// As ssh-keygen calls it.
pub(super) fn kind(algorithm: &Algorithm) -> String {
    match algorithm {
        Algorithm::Ed25519 => "ED25519".to_owned(),
        Algorithm::Ecdsa { .. } => "ECDSA".to_owned(),
        Algorithm::Rsa { .. } => "RSA".to_owned(),
        other => other.as_str().to_uppercase(),
    }
}

/// Asks for a key of a kind that is known already. Others would look like a changed key.
pub(super) fn preferred(known: &[Algorithm]) -> Preferred {
    let is_known = |algorithm: &Algorithm| {
        known.iter().any(|known| match (known, algorithm) {
            // The same key, whatever it signs with.
            (Algorithm::Rsa { .. }, Algorithm::Rsa { .. }) => true,
            (known, algorithm) => known == algorithm,
        })
    };
    let usual = Preferred::default();
    let mut key = usual.key.to_vec();
    key.sort_by_key(|algorithm| !is_known(algorithm));
    Preferred {
        key: Cow::Owned(key),
        ..usual
    }
}

/// The end of a connection.
pub(crate) struct Loss {
    pub(super) reason: String,
    /// The server took its leave. Otherwise the network failed, or the server did.
    pub(super) is_said: bool,
}

/// The key of the server, when it is not simply the right one.
pub(super) struct Shown {
    pub(super) key: PublicKey,
    pub(super) known: Result<Known, String>,
}

/// Hears what the server says beside the terminals.
pub(crate) struct Ears {
    pub(super) host: String,
    pub(super) port: u16,
    pub(super) known_hosts: KnownHosts,
    pub(super) shown: Arc<Mutex<Option<Shown>>>,
    pub(super) lost: Option<oneshot::Sender<Loss>>,
    pub(super) guests: Option<Arc<Guests>>,
}

impl client::Handler for Ears {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        // Certificates are never asked for.
        let PublicKeyOrCertificate::PublicKey { key, .. } = key else {
            return Ok(false);
        };
        let (known_hosts, host, port) = (self.known_hosts.clone(), self.host.clone(), self.port);
        let checked = key.clone();
        let known = aside(move || known_hosts.check(&host, port, &checked)).await;
        if matches!(known, Ok(Known::Yes)) {
            return Ok(true);
        }
        *self.shown.lock().unwrap_or_else(PoisonError::into_inner) = Some(Shown {
            key: key.clone(),
            known: known.map_err(|error| unreadable(&error)),
        });
        Ok(false)
    }

    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        channel: russh::Channel<client::Msg>,
        _: &str,
        port: u32,
        _: &str,
        _: u32,
        reply: client::ChannelOpenHandle,
        _: &mut client::Session,
    ) -> Result<(), Self::Error> {
        // Whatever is dropped here is refused.
        if let Some(guests) = &self.guests {
            guests.receive(port, (channel, reply)).await;
        }
        Ok(())
    }

    async fn disconnected(
        &mut self,
        reason: DisconnectReason<Self::Error>,
    ) -> Result<(), Self::Error> {
        let is_said = matches!(reason, DisconnectReason::ReceivedDisconnect(_));
        let (reason, result) = match reason {
            DisconnectReason::ReceivedDisconnect(_) => {
                (format!("{} closed the connection", self.host), Ok(()))
            }
            DisconnectReason::Error(error) => (words(&error, &self.host, self.port), Err(error)),
        };
        if let Some(lost) = self.lost.take() {
            let _ = lost.send(Loss { reason, is_said });
        }
        result
    }
}

impl Worker {
    /// Gets as far as the key of the server, and no further if it is not the right one.
    pub(super) async fn open(
        &mut self,
        before: Option<(String, Arc<Server>)>,
    ) -> Result<(Server, oneshot::Receiver<Loss>), Stop> {
        let Address { host, port, .. } = self.me.address.clone();
        let known_hosts = self.settings.known_hosts.clone();
        let kinds = {
            let (known_hosts, host) = (known_hosts.clone(), host.clone());
            self.unless_closed(aside(move || known_hosts.kinds(&host, port)))
                .await?
        };
        let kinds = kinds.map_err(|error| Stop::Refused(unreadable(&error)))?;
        let mut config = client::Config::default();
        config.preferred = preferred(&kinds);
        config.preferred.compression = Cow::Borrowed(if self.settings.compression {
            &[
                compression::ZLIB_LEGACY,
                compression::ZLIB,
                compression::NONE,
            ]
        } else {
            &[compression::NONE]
        });
        config.keepalive_interval = Some(self.settings.times.alive);
        config.keepalive_max = UNANSWERED;
        config.nodelay = true;
        // The library stops the whole connection when the queue of one channel is full. The window of
        // SSH has to be full before that, even if every byte came alone.
        config.window_size = WINDOW;
        config.channel_buffer_size = WINDOW as usize;
        let config = Arc::new(config);
        let shown = Arc::new(Mutex::new(None));
        let (lost, is_lost) = oneshot::channel();
        let ears = Ears {
            host: host.clone(),
            port,
            known_hosts,
            shown: shown.clone(),
            lost: Some(lost),
            // One on the way has nothing to bring.
            guests: self.by.is_none().then(|| self.tunnels.guests()),
        };
        let way: Option<Box<dyn Line>> = match (before, self.gate.take()) {
            (Some((name, before)), gate) => {
                self.gate = gate;
                let opening = before.channel_open_direct_tcpip(&*host, port.into(), "127.0.0.1", 0);
                let opening = timeout(self.settings.times.connect, opening);
                match self.unless_closed(opening).await? {
                    Ok(Ok(channel)) => Some(Box::new(channel.into_stream())),
                    Ok(Err(russh::Error::ChannelOpenFailure(_))) => {
                        return Err(Stop::Failed(format!("{name} does not reach {host}")));
                    }
                    Ok(Err(error)) => return Err(Stop::Failed(self.words(&error))),
                    Err(_) => {
                        return Err(Stop::Failed(format!("{host} did not answer in time")));
                    }
                }
            }
            (None, Some(gate)) => {
                let (gate, stream) = self.pass(gate, &host, port).await;
                self.gate = Some(gate);
                Some(Box::new(stream?))
            }
            (None, None) => None,
        };
        let connecting = timeout(self.settings.times.connect, async {
            if let Some(way) = way {
                return client::connect_stream(config, way, ears).await;
            }
            let stream = TcpStream::connect((host.as_str(), port)).await?;
            stream.set_nodelay(true)?;
            client::connect_stream(config, stream, ears).await
        });
        let connected = self.unless_closed(connecting).await?;
        let shown = shown.lock().unwrap_or_else(PoisonError::into_inner).take();
        match (connected, shown) {
            (Ok(Ok(server)), _) => Ok((server, is_lost)),
            (_, Some(shown)) => Err(self.judge(shown).await),
            (Ok(Err(error)), None) => Err(Stop::Failed(self.words(&error))),
            (Err(_), None) => Err(Stop::Failed(format!("{host} did not answer in time"))),
        }
    }

    /// Through the proxy. It may want a password of its own.
    pub(crate) async fn pass(
        &mut self,
        mut gate: Gate,
        host: &str,
        port: u16,
    ) -> (Gate, Result<TcpStream, Stop>) {
        let by = self.by.replace(gate.proxy.address.host.clone());
        std::mem::swap(&mut self.me, &mut gate.me);
        let passed = self.pass_as_guest(&gate.proxy, &mut gate.secret, host, port);
        let passed = passed.await;
        std::mem::swap(&mut self.me, &mut gate.me);
        self.by = by;
        (gate, passed)
    }

    pub(super) async fn pass_as_guest(
        &mut self,
        proxy: &Proxy,
        kept: &mut Option<Secret>,
        host: &str,
        port: u16,
    ) -> Result<TcpStream, Stop> {
        let name = &proxy.address.host;
        let entry = Entry::password(&proxy.address);
        let mut is_again = false;
        loop {
            if let (Some(user), None) = (&proxy.address.user, &kept) {
                let was_kept = self.me.secrets.is_wrong(&entry);
                let question = Question::Password {
                    user: user.clone(),
                    is_again: is_again && !was_kept,
                    was_kept,
                    is_free: false,
                    said: None,
                };
                *kept = Some(self.secret(None, &entry, question).await?);
            }
            let patience = self.settings.times.connect;
            let reaching = route::reach(proxy, kept.as_ref(), host, port, patience);
            let reaching = timeout(patience * 2, reaching);
            return match self.unless_closed(reaching).await? {
                Ok(Ok(stream)) => {
                    self.me.secrets.settle().await;
                    Ok(stream)
                }
                Ok(Err(Refusal::Login)) if kept.take().is_some() => {
                    self.me.secrets.was_wrong();
                    is_again = true;
                    continue;
                }
                Ok(Err(Refusal::Login)) => Err(Stop::Refused(format!(
                    "The proxy {name} wants a user name and a password"
                ))),
                Ok(Err(Refusal::Says(said))) => {
                    // It listens to those it knows, so the password was not the reason.
                    self.me.secrets.is_innocent();
                    Err(Stop::Failed(format!(
                        "The proxy {name} does not help: {said}"
                    )))
                }
                Ok(Err(Refusal::Unreached(error))) => {
                    self.me.secrets.is_innocent();
                    let said = words(&error.into(), name, proxy.address.port);
                    Err(Stop::Failed(format!("Proxy: {said}")))
                }
                Ok(Err(Refusal::Failed(error))) => {
                    let said = words(&error.into(), name, proxy.address.port);
                    Err(Stop::Failed(format!("Proxy: {said}")))
                }
                Err(_) => Err(Stop::Failed(format!(
                    "The proxy {name} did not answer in time"
                ))),
            };
        }
    }

    /// The connection is closed by now: no server has to wait until the fingerprint is compared.
    pub(super) async fn judge(&mut self, shown: Shown) -> Stop {
        let Shown { key, known } = shown;
        let now = key.fingerprint(HashAlg::Sha256).to_string();
        let (question, is_new) = match known {
            Ok(Known::New) => (
                Question::NewKey {
                    kind: kind(&key.algorithm()),
                    fingerprint: now,
                },
                true,
            ),
            Ok(Known::Changed { before }) => (Question::ChangedKey { before, now }, false),
            Ok(Known::Revoked) => {
                return Stop::Refused(format!(
                    "The key of {} was revoked in known_hosts",
                    self.me.address.host
                ));
            }
            // Is not kept, or the connection would have gone on.
            Ok(Known::Yes) => return Stop::Again,
            Err(reason) => return Stop::Refused(reason),
        };
        // It was meant for the server with the other key.
        self.me.late = None;
        match self.ask(&question).await {
            Ok(Answer::Trust) => {}
            Ok(_) => return Stop::Closed,
            Err(stop) => return stop,
        }
        let Address { host, port, .. } = self.me.address.clone();
        let known_hosts = self.settings.known_hosts.clone();
        let written = aside(move || {
            if is_new {
                known_hosts.remember(&host, port, &key)
            } else {
                known_hosts.replace(&host, port, &key)
            }
        });
        match self.unless_closed(written).await {
            // The key is checked once more there. It may be another one again.
            Ok(Ok(())) => Stop::Again,
            Ok(Err(error)) => Stop::Refused(format!("known_hosts cannot be written: {error}")),
            Err(stop) => stop,
        }
    }
}
