//! A connection that works.

use super::*;

pub(super) async fn ping(
    server: Arc<Server>,
    pause: Duration,
    timed: mpsc::UnboundedSender<Duration>,
) {
    loop {
        let start = Instant::now();
        if server.send_ping().await.is_err() || server.is_closed() {
            return;
        }
        if timed.send(start.elapsed()).is_err() {
            return;
        }
        sleep(pause).await;
    }
}

impl Worker {
    pub(super) async fn work(&mut self, server: Server, mut lost: oneshot::Receiver<Loss>) -> Stop {
        let server = Arc::new(server);
        self.transfers
            .has_line(Some(transfers::Line::Ssh(Arc::downgrade(&server))));
        self.tunnels.has_line(Some(server.clone()));
        self.tell(Status::Works { answers_in: None });
        let (timed, mut times) = mpsc::unbounded_channel();
        let _pings = Aborted(tokio::spawn(ping(
            server.clone(),
            self.settings.times.alive,
            timed,
        )));
        loop {
            tokio::select! {
                reason = &mut lost => {
                    let gone = || format!("{} closed the connection", self.me.address.host);
                    let reason = reason.map_or_else(|_| gone(), |loss| loss.reason);
                    return self.blame(Stop::Failed(reason)).await;
                }
                Some(time) = times.recv() => {
                    self.tell(Status::Works { answers_in: Some(time) });
                }
                order = self.orders.recv() => match order {
                    order @ (None | Some(Order::Close)) => {
                        if order.is_none() {
                            // Half finished files need the connection once more.
                            self.transfers.stop().await;
                        }
                        let bye = server.disconnect(Disconnect::ByApplication, "", "");
                        let _ = timeout(Duration::from_secs(1), bye).await;
                        return Stop::Closed;
                    }
                    Some(Order::Shell { start, opened }) => {
                        let (server, name) = (server.clone(), self.me.address.host.clone());
                        // The server may take its time. The session goes on meanwhile.
                        tokio::spawn(async move {
                            let open = match start.hold.clone() {
                                Some(hold) => kept::open(server, name, start, hold).await,
                                None => remote::open(server, name, start).await,
                            };
                            let open = open.map(|(remote, said)| (Shell::from(remote), said));
                            let _ = opened.send(open);
                        });
                    }
                    Some(Order::Files { opened }) => {
                        let (server, wait) = (server.clone(), self.settings.times.connect);
                        let answer = self.settings.times.files;
                        tokio::spawn(async move {
                            let _ = opened.send(files::open(server, wait, answer).await);
                        });
                    }
                    Some(Order::Raise { raised, opened }) => {
                        let (server, answer) = (server.clone(), self.settings.times.files);
                        tokio::spawn(async move {
                            let _ = opened.send(raise::open(server, raised, answer).await);
                        });
                    }
                    Some(Order::Look { seen }) => {
                        let server = server.clone();
                        tokio::spawn(async move {
                            let _ = seen.send(health::ask(server).await);
                        });
                    }
                    Some(Order::Ask { command, answer }) => {
                        let server = Arc::downgrade(&server);
                        tokio::spawn(async move {
                            let asking = file_work::answer(&server, command.into_bytes(), SAID);
                            let said = timeout(PATIENCE, asking).await;
                            let _ = answer.send(said.ok().and_then(Result::ok).map(|it| it.1));
                        });
                    }
                    Some(Order::Pulse { begun }) => {
                        let _ = begun.send(Pulse::begin(Arc::downgrade(&server)));
                    }
                    Some(Order::Run { script, patience, mut said }) => {
                        let server = server.clone();
                        tokio::spawn(async move {
                            tokio::select! {
                                (all, is_whole) = health::run(server, &script, patience) => {
                                    if is_whole {
                                        let _ = said.send(all);
                                    }
                                }
                                () = said.closed() => {}
                            }
                        });
                    }
                    Some(Order::RunAsRoot { raised, script, patience, said }) => {
                        let server = Arc::downgrade(&server);
                        tokio::spawn(async move {
                            let asking = raised.say(&server, script.as_bytes(), SAID);
                            let told = match timeout(patience, asking).await {
                                Ok(told) => told.map(Some),
                                Err(_) => Ok(None),
                            };
                            let _ = said.send(told);
                        });
                    }
                    Some(Order::Helper { begun }) => {
                        let server = Arc::downgrade(&server);
                        let open: completion::Open =
                            Box::new(move || Box::pin(completion::open(server.clone())));
                        tokio::spawn(async move {
                            let _ = begun.send(Helper::begin(open).await);
                        });
                    }
                    Some(Order::Answer(_) | Order::Reconnect) => {}
                }
            }
        }
    }
}
