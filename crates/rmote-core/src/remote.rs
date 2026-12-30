//! A shell on a server, in a channel of a connection that others use, too.

use std::sync::Arc;

use async_channel::{Receiver, Sender};
use russh::{Channel, ChannelMsg, ChannelReadHalf, ChannelWriteHalf, client::Msg};
use tokio::sync::{mpsc, watch};

use crate::{
    Error, Said, Start,
    session::Server,
    shell::{PIECE, PIECES},
};

pub(crate) enum Order {
    Write(Vec<u8>),
    Resize(u16, u16),
}

pub struct Remote {
    orders: mpsc::UnboundedSender<Order>,
    /// Dropped with the shell. What waits for the server then stops waiting.
    _is_needed: watch::Sender<()>,
}

impl Remote {
    pub(crate) fn new(orders: mpsc::UnboundedSender<Order>, is_needed: watch::Sender<()>) -> Self {
        Self {
            orders,
            _is_needed: is_needed,
        }
    }

    pub fn write(&self, bytes: Vec<u8>) -> Result<(), Error> {
        self.orders
            .send(Order::Write(bytes))
            .map_err(|_| Error::Lost)
    }

    pub fn resize(&self, columns: u16, lines: u16) -> Result<(), Error> {
        self.orders
            .send(Order::Resize(columns, lines))
            .map_err(|_| Error::Lost)
    }
}

pub async fn open(
    server: Arc<Server>,
    name: String,
    start: Start,
) -> Result<(Remote, Receiver<Said>), Error> {
    let failed = |reason: String| Error::NotStarted {
        name: name.clone(),
        reason,
    };
    // Without the connection it is no refusal: the next one brings a shell.
    let mut channel = match server.channel_open_session().await {
        Ok(channel) => channel,
        Err(error @ russh::Error::ChannelOpenFailure(_)) => return Err(failed(error.to_string())),
        Err(_) => return Err(Error::Lost),
    };
    let (columns, lines) = (start.columns.into(), start.lines.into());
    let command = start.command.filter(|command| !command.trim().is_empty());
    let asked = async {
        channel
            .request_pty(false, &start.kind, columns, lines, 0, 0, &[])
            .await?;
        match command {
            // On a line of its own, whatever the command ends with.
            Some(command) if start.stays_open => {
                let both = format!("{command}\nexec \"$SHELL\" -l");
                channel.exec(true, both).await
            }
            Some(command) => channel.exec(true, command).await,
            None => channel.request_shell(true).await,
        }
    };
    asked.await.map_err(|_| Error::Lost)?;
    // Somebody may be greeted before the shell is confirmed.
    let early = confirmed(&mut channel)
        .await?
        .ok_or_else(|| failed("the server gives no shell to this user".to_owned()))?;

    let (output, said) = async_channel::bounded(PIECES);
    let (orders, ordered) = mpsc::unbounded_channel();
    let (is_needed, needed) = watch::channel(());
    let (from, to) = channel.split();
    tokio::spawn(listen(from, early, output, needed.clone()));
    tokio::spawn(speak(to, ordered, needed));
    Ok((Remote::new(orders, is_needed), said))
}

/// What came before the shell, or `None` when there will be none.
pub async fn confirmed(channel: &mut Channel<Msg>) -> Result<Option<Vec<Vec<u8>>>, Error> {
    let mut early = Vec::new();
    loop {
        match channel.wait().await.ok_or(Error::Lost)? {
            ChannelMsg::Success => return Ok(Some(early)),
            ChannelMsg::Failure | ChannelMsg::Close | ChannelMsg::Eof => return Ok(None),
            ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. } => {
                early.push(data.to_vec());
            }
            _ => {}
        }
    }
}

async fn listen(
    mut from: ChannelReadHalf,
    early: Vec<Vec<u8>>,
    output: Sender<Said>,
    mut needed: watch::Receiver<()>,
) {
    let hearing = async {
        for bytes in early {
            output.send(Said::Bytes(bytes)).await.ok()?;
        }
        let mut code = None;
        loop {
            match from.wait().await {
                Some(ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. }) => {
                    // Waits when nobody reads. Then the server has to wait, too.
                    // The library puts together what has come meanwhile, up to a whole window.
                    for piece in data.chunks(PIECE) {
                        output.send(Said::Bytes(piece.to_vec())).await.ok()?;
                    }
                }
                Some(ChannelMsg::ExitStatus { exit_status }) => code = Some(exit_status),
                Some(ChannelMsg::Close) => return Some(Said::Ended { code }),
                Some(_) => {}
                None => return Some(Said::Lost),
            }
        }
    };
    let end = tokio::select! {
        end = hearing => end,
        _ = needed.changed() => None,
    };
    if let Some(end) = end {
        let _ = output.send(end).await;
    }
}

async fn speak(
    to: ChannelWriteHalf<Msg>,
    mut ordered: mpsc::UnboundedReceiver<Order>,
    mut needed: watch::Receiver<()>,
) {
    let speaking = async {
        while let Some(order) = ordered.recv().await {
            let done = match order {
                Order::Write(bytes) => to.data_bytes(bytes).await,
                Order::Resize(columns, lines) => {
                    to.window_change(columns.into(), lines.into(), 0, 0).await
                }
            };
            if done.is_err() {
                return;
            }
        }
    };
    tokio::select! {
        () = speaking => {}
        _ = needed.changed() => {}
    }
    let _ = to.close().await;
}
