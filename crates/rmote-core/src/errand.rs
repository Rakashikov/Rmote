//! A session beside the terminals, in which something small runs.

use std::sync::Arc;

use russh::{ChannelMsg, ChannelReadHalf, ChannelWriteHalf, Error, Sig, client::Msg};
use tokio::{runtime::Handle, sync::oneshot};

use crate::session::Server;

/// It ends there as soon as this is dropped, whatever hangs in it. A server allows only a few
/// sessions, and the terminals need them.
pub(crate) struct Errand {
    hears: ChannelReadHalf,
    tells: Arc<ChannelWriteHalf<Msg>>,
    is_over: bool,
}

impl Errand {
    pub async fn begin(server: Arc<Server>, command: &str) -> Result<Self, Error> {
        let (begun, beginning) = oneshot::channel();
        // Aside: it may begin when nobody waits any more, and has to end all the same.
        tokio::spawn(async move {
            let opened = server.channel_open_session().await;
            // Whoever closes the connection meanwhile must be able to.
            drop(server);
            let _ = begun.send(opened.map(|channel| {
                let (hears, tells) = channel.split();
                Self {
                    hears,
                    tells: Arc::new(tells),
                    is_over: false,
                }
            }));
        });
        let errand = beginning.await.unwrap_or(Err(Error::Disconnect))?;
        errand.tells.exec(true, command).await?;
        Ok(errand)
    }

    pub async fn tell(&self, text: &str) -> Result<(), Error> {
        self.tells.data(text.as_bytes()).await
    }

    /// Nothing more is told.
    pub async fn finish(&self) -> Result<(), Error> {
        self.tells.eof().await
    }

    pub async fn hear(&mut self) -> Option<ChannelMsg> {
        let said = self.hears.wait().await;
        self.is_over |= matches!(said, None | Some(ChannelMsg::Close));
        said
    }
}

impl Drop for Errand {
    fn drop(&mut self) {
        if let Ok(net) = Handle::try_current()
            && !self.is_over
        {
            let tells = self.tells.clone();
            net.spawn(async move {
                let _ = tells.signal(Sig::KILL).await;
                let _ = tells.close().await;
            });
        }
    }
}
