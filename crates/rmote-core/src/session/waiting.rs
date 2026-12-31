//! The connection waits: for the user, or until it tries again.

use super::*;

impl Worker {
    /// Until it is time to try again. `false` when nobody needs the session any more.
    pub(super) async fn rest(&mut self, mut next: Option<Instant>) -> bool {
        loop {
            let time = async {
                match next {
                    Some(next) => sleep_until(next.into()).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                () = time => return true,
                order = self.orders.recv() => match order {
                    None => return false,
                    Some(Order::Reconnect) => return true,
                    Some(Order::Close) => {
                        if next.take().is_some() {
                            self.begin_anew();
                            self.tell(Status::Closed);
                        }
                    }
                    Some(
                        Order::Answer(_)
                        | Order::Shell { .. }
                        | Order::Files { .. }
                        | Order::Raise { .. }
                        | Order::Look { .. }
                        | Order::Ask { .. }
                        | Order::Helper { .. }
                        | Order::Pulse { .. }
                        | Order::Run { .. }
                        | Order::RunAsRoot { .. },
                    ) => {}
                }
            }
        }
    }

    /// Does something that takes time, unless the user closes the session.
    pub(crate) async fn unless_closed<T>(
        &mut self,
        work: impl Future<Output = T>,
    ) -> Result<T, Stop> {
        let mut work = pin!(work);
        loop {
            tokio::select! {
                done = &mut work => return Ok(done),
                order = self.orders.recv() => {
                    if matches!(order, None | Some(Order::Close)) {
                        return Err(Stop::Closed);
                    }
                }
            }
        }
    }

    pub(crate) async fn ask(&mut self, question: &Question) -> Result<Answer, Stop> {
        self.tell(Status::Asks {
            question: question.clone(),
            by: self.by.clone(),
        });
        loop {
            match self.orders.recv().await {
                None | Some(Order::Close | Order::Answer(Answer::Cancel)) => {
                    return Err(Stop::Closed);
                }
                Some(Order::Answer(answer)) => return Ok(answer),
                Some(
                    Order::Reconnect
                    | Order::Shell { .. }
                    | Order::Files { .. }
                    | Order::Raise { .. }
                    | Order::Look { .. }
                    | Order::Ask { .. }
                    | Order::Helper { .. }
                    | Order::Pulse { .. }
                    | Order::Run { .. }
                    | Order::RunAsRoot { .. },
                ) => {}
            }
        }
    }

    pub(crate) fn has_late(&self, question: &Question) -> bool {
        self.me
            .late
            .as_ref()
            .is_some_and(|(asked, _)| asked.is_like(question))
    }

    /// People need longer for an answer than some servers wait. Then the answer is kept for the next
    /// connection, once.
    pub(crate) async fn ask_beside(
        &mut self,
        server: Option<&Server>,
        question: Question,
    ) -> Result<Answer, Stop> {
        self.me.given = None;
        if let Some((_, answer)) = self.me.late.take_if(|(asked, _)| asked.is_like(&question)) {
            return Ok(answer);
        }
        let answer = self.ask(&question).await?;
        if server.is_some_and(Server::is_closed) {
            self.me.late = Some((question, answer));
            return Err(Stop::Again);
        }
        self.tell(match server {
            Some(_) => Status::SigningIn,
            None => Status::Connecting,
        });
        self.me.given = Some((question, answer.clone()));
        Ok(answer)
    }
}
