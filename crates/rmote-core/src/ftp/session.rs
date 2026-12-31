//! The way in to a server of FTP: is it the right one, does it encrypt, and who are you?

use std::{io, sync::Arc, time::Duration};

use tokio::{
    sync::{mpsc, watch},
    time::sleep,
};

use super::{
    Encryption, Ftp,
    line::{Dial, Line, Login, Secure, Trouble},
    tls::{self, Judge},
};
use crate::{
    Address, Answer, Error, Files, FtpSettings, Question, Secret, SeenCertificate, Status, With,
    route::Refusal,
    session::{Aborted, Order, Stop, Worker, aside, words},
    storage::Storage,
    transfers,
};

/// Whoever is called so has no password. It is told only out of custom.
const NOBODY: &str = "anonymous";
/// What a server hears from a guest.
const GUEST: &str = "rmote@example.com";

impl Worker {
    pub(crate) async fn sign_on_ftp(&mut self) -> Result<Ftp, Stop> {
        self.tell(Status::Connecting);
        self.look_at_wishes();
        let Some(ftp) = self.settings.ftp.clone() else {
            return Err(Stop::Again);
        };
        if let Some(problem) = &self.settings.route.problem {
            return Err(Stop::Refused(problem.clone()));
        }
        if !self.settings.route.hops.is_empty() {
            let why = "RMote does not reach servers of FTP through other servers";
            return Err(Stop::Refused(why.to_owned()));
        }
        let (way, credential) = (self.settings.way.clone(), self.settings.credential);
        self.choose_way(way, credential).await?;
        if let Some(one) = &self.me.credential
            && one.with != With::Password
        {
            let why = "This credential has no password, and FTP knows nothing else";
            return Err(Stop::Refused(why.to_owned()));
        }
        self.me.secrets.begin();

        let (closing, is_closing) = watch::channel(false);
        let mut dial = self.dial(&ftp, is_closing).await?;
        let mut line = self.arrive_ftp(&ftp, &mut dial).await?;
        self.tell(Status::SigningIn);
        let secret = match self.login(&mut line).await {
            Ok(secret) => secret,
            Err(stop) => return Err(stop),
        };
        let settling = self.unless_closed(line.settle()).await?;
        let home = settling.map_err(|trouble| self.stopped(trouble))?;
        self.me.late = None;
        self.me.given = None;
        self.me.secrets.settle().await;
        if dial.secure != Secure::No {
            let Address { host, port, .. } = self.me.address.clone();
            let noting = aside(move || {
                let known = ftp.certificates.of(&host, port).map_err(io::Error::other)?;
                if known.encrypts {
                    return Ok(());
                }
                ftp.certificates
                    .encrypts(&host, port)
                    .map_err(io::Error::other)
            });
            // Without the note the next question is only less strict.
            let _ = self.unless_closed(noting).await?;
        }
        let user = self.me.user.clone();
        Ok(Ftp::new(dial, user, secret, home, line, closing))
    }

    async fn dial(
        &mut self,
        ftp: &FtpSettings,
        closing: watch::Receiver<bool>,
    ) -> Result<Dial, Stop> {
        let Address { host, port, .. } = self.me.address.clone();
        let secure = match ftp.encryption {
            Encryption::Possible => Secure::Explicit,
            Encryption::Implicit => Secure::Implicit,
            Encryption::None => Secure::No,
        };
        let mut dial = Dial {
            host: host.clone(),
            port,
            secure,
            config: None,
            judge: None,
            proxy: None,
            connect: self.settings.times.connect,
            answer: self.settings.times.files,
            closing,
        };
        if secure != Secure::No {
            let certificates = ftp.certificates.clone();
            let looking = aside(move || {
                let known = certificates.of(&host, port).map_err(io::Error::other)?;
                let judge = Arc::new(Judge::new(tls::roots(), known.fingerprint));
                Ok((tls::config(judge.clone())?, judge))
            });
            let looked = self.unless_closed(looking).await?;
            let (config, judge) = looked.map_err(|error| {
                Stop::Refused(format!("The list of certificates cannot be read: {error}"))
            })?;
            (dial.config, dial.judge) = (Some(config), Some(judge));
        }
        // It may want a password of its own, so somebody has to be asked before.
        if let Some(gate) = self.gate.take() {
            let (gate, passed) = self.pass(gate, &dial.host, port).await;
            let known = (gate.proxy.clone(), gate.secret.clone());
            self.gate = Some(gate);
            passed?;
            dial.proxy = Some(known);
        }
        Ok(dial)
    }

    /// As far as nobody has said who they are.
    async fn arrive_ftp(&mut self, ftp: &FtpSettings, dial: &mut Dial) -> Result<Line, Stop> {
        loop {
            match self.unless_closed(Line::open(dial)).await? {
                Ok(line) => return Ok(line),
                Err(Trouble::Open) => {
                    if !self.goes_open {
                        self.warn(ftp).await?;
                        self.goes_open = true;
                        self.tell(Status::Connecting);
                    }
                    // Once more from the beginning: nobody knows what was understood.
                    dial.secure = Secure::No;
                    (dial.config, dial.judge) = (None, None);
                }
                Err(Trouble::Untrusted(seen)) => return Err(self.show(ftp, *seen).await),
                Err(trouble) => return Err(self.stopped(trouble)),
            }
        }
    }

    async fn warn(&mut self, ftp: &FtpSettings) -> Result<(), Stop> {
        let Address { host, port, .. } = self.me.address.clone();
        let certificates = ftp.certificates.clone();
        let looking = aside(move || certificates.of(&host, port).map_err(io::Error::other));
        let known = self.unless_closed(looking).await?;
        let did_encrypt = known.is_ok_and(|known| known.encrypts);
        match self.ask(&Question::Unencrypted { did_encrypt }).await? {
            Answer::Trust => Ok(()),
            _ => Err(Stop::Closed),
        }
    }

    /// The connection is closed by now: no server has to wait until fingerprints are compared.
    async fn show(&mut self, ftp: &FtpSettings, seen: SeenCertificate) -> Stop {
        let Address { host, port, .. } = self.me.address.clone();
        let certificates = ftp.certificates.clone();
        let looking = {
            let host = host.clone();
            aside(move || certificates.of(&host, port).map_err(io::Error::other))
        };
        let known = match self.unless_closed(looking).await {
            Ok(known) => known.unwrap_or_default(),
            Err(stop) => return stop,
        };
        let fingerprint = seen.fingerprint.clone();
        let question = match known.fingerprint {
            Some(before) => Question::ChangedCertificate {
                before: Some(before),
                now: seen,
            },
            // Windows trusted another one until now.
            None if known.encrypts => Question::ChangedCertificate {
                before: None,
                now: seen,
            },
            None => Question::NewCertificate(seen),
        };
        // It was meant for the server with the other one.
        self.me.late = None;
        match self.ask(&question).await {
            Ok(Answer::Trust) => {}
            Ok(_) => return Stop::Closed,
            Err(stop) => return stop,
        }
        let certificates = ftp.certificates.clone();
        let writing = aside(move || {
            certificates
                .trust(&host, port, fingerprint)
                .map_err(io::Error::other)
        });
        match self.unless_closed(writing).await {
            // It is looked at once more there. It may be another one again.
            Ok(Ok(())) => Stop::Again,
            Ok(Err(error)) => Stop::Refused(format!(
                "The list of certificates cannot be written: {error}"
            )),
            Err(stop) => stop,
        }
    }

    /// The secret that was right.
    async fn login(&mut self, line: &mut Line) -> Result<Secret, Stop> {
        let was_typed = self.me.typed.is_some();
        let user = self.who(None).await?;
        let is_new = !was_typed && self.me.typed.is_some();
        self.me.user.clone_from(&user);
        let is_guest = user.eq_ignore_ascii_case(NOBODY);
        let mut is_again = false;
        loop {
            let secret = if is_guest && !is_again {
                Secret::from(GUEST.to_owned())
            } else {
                self.password(None, is_again).await?
            };
            self.tell(Status::SigningIn);
            let trying = self.unless_closed(line.login(&user, &secret)).await?;
            match trying {
                Ok(Login::In) => return Ok(secret),
                Ok(Login::Wrong(said)) => {
                    self.me.given = None;
                    self.me.refusal = Some(said).filter(|said| !said.is_empty());
                    self.me.secrets.was_wrong();
                    is_again = true;
                }
                Ok(Login::Full(why)) => {
                    // "Too many wrong passwords" is not about others.
                    if !why.to_lowercase().contains("password") {
                        self.me.secrets.is_innocent();
                    }
                    let host = &self.me.address.host;
                    // After a loss it may not have noticed yet that we are gone.
                    return Err(Stop::Failed(format!(
                        "{host} does not let {user} in: {why}"
                    )));
                }
                Ok(Login::No(why)) => {
                    self.me.secrets.is_innocent();
                    let host = &self.me.address.host;
                    return Err(Stop::Refused(format!(
                        "{host} does not let {user} in: {why}"
                    )));
                }
                // People need longer for an answer than some servers wait. It is used once more.
                Err(trouble) => {
                    if let Some(given) = self.me.given.take()
                        // When it says goodbye, it has heard enough.
                        && !matches!(trouble, Trouble::Closed | Trouble::Says(_))
                    {
                        self.me.late = Some(given);
                        return Err(Stop::Again);
                    }
                    // Hanging up may be its answer to a wrong one.
                    if !line.has_told {
                        self.me.secrets.is_innocent();
                    }
                    // The same for the name, which is known by now.
                    if is_new && !matches!(trouble, Trouble::Closed | Trouble::Says(_)) {
                        return Err(Stop::Again);
                    }
                    return Err(self.stopped(trouble));
                }
            }
        }
    }

    fn stopped(&self, trouble: Trouble) -> Stop {
        let Address { host, port, .. } = &self.me.address;
        match trouble {
            Trouble::Closed => Stop::Closed,
            Trouble::Io(error) => Stop::Failed(words(&error.into(), host, *port)),
            Trouble::Late => Stop::Failed(format!("{host} did not answer in time")),
            Trouble::Nonsense => Stop::Refused(format!("{host} does not speak FTP on port {port}")),
            Trouble::Says(said) => Stop::Failed(format!("{host} says: {said}")),
            Trouble::Wrong => Stop::Failed(format!("{host} does not accept the password any more")),
            Trouble::Name => Stop::Refused("FTP cannot tell a name with a line break".to_owned()),
            Trouble::Open => Stop::Refused(format!("{host} cannot encrypt")),
            Trouble::Untrusted(_) => {
                Stop::Refused(format!("{host} shows more than one certificate"))
            }
            Trouble::Tls(said) => Stop::Refused(format!("{host}: {said}")),
            Trouble::Proxy(refusal) => Stop::Failed(match refusal {
                Refusal::Says(said) => format!("The proxy does not help: {said}"),
                _ => format!("The proxy does not reach {host}"),
            }),
        }
    }

    pub(crate) async fn work_ftp(&mut self, ftp: &Ftp) -> Stop {
        self.transfers
            .has_line(Some(transfers::Line::Ftp(ftp.clone())));
        self.tell(Status::Works { answers_in: None });
        let (telling, mut told) = mpsc::unbounded_channel();
        let pause = self.settings.times.alive * 2;
        let _looks = Aborted(tokio::spawn(look(ftp.clone(), pause, telling)));
        loop {
            tokio::select! {
                Some(seen) = told.recv() => match seen {
                    Ok(Some(time)) => self.tell(Status::Works { answers_in: Some(time) }),
                    Ok(None) => {}
                    Err(trouble) => {
                        return match self.stopped(trouble) {
                            Stop::Refused(why) => Stop::Failed(why),
                            stop => stop,
                        };
                    }
                },
                order = self.orders.recv() => match order {
                    None => {
                        // Half finished files need the connection once more.
                        self.transfers.stop().await;
                        return Stop::Closed;
                    }
                    Some(Order::Close) => return Stop::Closed,
                    Some(Order::Files { opened }) => {
                        let storage = Arc::new(Storage::Ftp(ftp.clone()));
                        let _ = opened.send(Ok(Files::alone(storage)));
                    }
                    Some(Order::Shell { opened, .. }) => {
                        let _ = opened.send(Err(Error::Lost));
                    }
                    // Nobody is there who could tell.
                    Some(_) => {}
                }
            }
        }
    }
}

/// Asks now and then, and whenever something has gone wrong, whether the server is there still.
async fn look(
    ftp: Ftp,
    pause: Duration,
    telling: mpsc::UnboundedSender<Result<Option<Duration>, Trouble>>,
) {
    loop {
        if telling.send(ftp.ping().await).is_err() {
            return;
        }
        tokio::select! {
            () = sleep(pause) => {}
            () = ftp.has_trouble() => {}
        }
    }
}
