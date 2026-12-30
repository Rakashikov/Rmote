//! The few words that a program says to a proxy before it is led on: SOCKS 5 without a password.

use std::{
    io,
    net::{Ipv4Addr, Ipv6Addr},
};

use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};

use crate::tunnels::End;

const VERSION: u8 = 5;
const NO_PASSWORD: u8 = 0;
const NOTHING_FITS: u8 = 0xff;
const CONNECT: u8 = 1;

#[derive(Clone, Copy)]
pub(crate) enum Reply {
    Done = 0,
    Forbidden = 2,
    Refused = 5,
    UnknownCommand = 7,
    UnknownAddress = 8,
}

fn wrong() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

/// Where it wants to go. A name is given on as it is: the server looks it up.
pub(crate) async fn listen<S: AsyncRead + AsyncWrite + Unpin>(stream: &mut S) -> io::Result<End> {
    if stream.read_u8().await? != VERSION {
        return Err(wrong());
    }
    let mut ways = vec![0; stream.read_u8().await?.into()];
    stream.read_exact(&mut ways).await?;
    if !ways.contains(&NO_PASSWORD) {
        stream.write_all(&[VERSION, NOTHING_FITS]).await?;
        return Err(wrong());
    }
    stream.write_all(&[VERSION, NO_PASSWORD]).await?;
    let mut head = [0; 4];
    stream.read_exact(&mut head).await?;
    let [version, command, _, kind] = head;
    if version != VERSION {
        return Err(wrong());
    }
    let host = match kind {
        1 => {
            let mut address = [0; 4];
            stream.read_exact(&mut address).await?;
            Ipv4Addr::from(address).to_string()
        }
        3 => {
            let mut name = vec![0; stream.read_u8().await?.into()];
            stream.read_exact(&mut name).await?;
            String::from_utf8(name).map_err(|_| wrong())?
        }
        4 => {
            let mut address = [0; 16];
            stream.read_exact(&mut address).await?;
            Ipv6Addr::from(address).to_string()
        }
        _ => {
            answer(stream, Reply::UnknownAddress).await?;
            return Err(wrong());
        }
    };
    let port = stream.read_u16().await?;
    if command != CONNECT {
        answer(stream, Reply::UnknownCommand).await?;
        return Err(wrong());
    }
    Ok(End { host, port })
}

pub(crate) async fn answer<S: AsyncWrite + Unpin>(stream: &mut S, reply: Reply) -> io::Result<()> {
    // The address from which it goes on is known to the server only.
    let words = [VERSION, reply as u8, 0, 1, 0, 0, 0, 0, 0, 0];
    stream.write_all(&words).await?;
    stream.flush().await
}
