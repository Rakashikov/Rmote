//! Through a proxy, by hand: both kinds need only a few bytes.

use std::{io, net::IpAddr, time::Duration};

use tokio::{
    io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _},
    net::TcpStream,
    time::timeout,
};
use zeroize::Zeroizing;

use crate::{Proxy, ProxyKind, Secret, sign_in::harmless};

/// Of an answer. No honest proxy has so much to say.
const ANSWER: usize = 8 * 1024;
const VERSION: u8 = 5;

pub(crate) trait Line: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Line for T {}

#[derive(Debug)]
pub(crate) enum Refusal {
    /// It wants a name and a password, or others.
    Login,
    /// In its own words.
    Says(String),
    /// It has not heard anything yet.
    Unreached(io::Error),
    Failed(io::Error),
}

impl From<io::Error> for Refusal {
    fn from(error: io::Error) -> Self {
        Self::Failed(error)
    }
}

/// The name of the server goes to the proxy as it is: it may know more names than this computer.
pub(crate) async fn reach(
    proxy: &Proxy,
    secret: Option<&Secret>,
    host: &str,
    port: u16,
    patience: Duration,
) -> Result<TcpStream, Refusal> {
    let connecting = TcpStream::connect((&*proxy.address.host, proxy.address.port));
    let connected = timeout(patience, connecting).await;
    let connected = connected.unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()));
    let mut stream = connected.map_err(Refusal::Unreached)?;
    stream.set_nodelay(true)?;
    let login = proxy.address.user.as_deref().zip(secret);
    match proxy.kind {
        ProxyKind::Socks5 => socks(&mut stream, login, host, port).await?,
        ProxyKind::Http => http(&mut stream, login, host, port).await?,
    }
    Ok(stream)
}

type Login<'a> = Option<(&'a str, &'a Secret)>;

fn says(text: &str) -> Refusal {
    Refusal::Says(text.to_owned())
}

/// Its length in one byte, and then the text.
fn counted(text: &str) -> Result<impl Iterator<Item = u8> + use<'_>, Refusal> {
    let length = u8::try_from(text.len())
        .map_err(|_| says("a name or a password is too long for the proxy"))?;
    Ok(std::iter::once(length).chain(text.bytes()))
}

async fn socks(
    stream: &mut (impl Line + ?Sized),
    login: Login<'_>,
    host: &str,
    port: u16,
) -> Result<(), Refusal> {
    let ways: &[u8] = if login.is_some() {
        &[VERSION, 2, 0, 2]
    } else {
        &[VERSION, 1, 0]
    };
    stream.write_all(ways).await?;
    let mut chosen = [0; 2];
    stream.read_exact(&mut chosen).await?;
    match (chosen, login) {
        ([VERSION, 0], _) => {}
        ([VERSION, 2], Some((user, secret))) => {
            let mut hello = Zeroizing::new(vec![1]);
            hello.extend(counted(user)?);
            hello.extend(counted(secret.text())?);
            stream.write_all(&hello).await?;
            let mut answer = [0; 2];
            stream.read_exact(&mut answer).await?;
            if answer[1] != 0 {
                return Err(Refusal::Login);
            }
        }
        ([VERSION, _], _) => return Err(Refusal::Login),
        _ => return Err(says("it does not speak SOCKS5")),
    }
    let mut wanted = vec![VERSION, 1, 0];
    match host.parse() {
        Ok(IpAddr::V4(ip)) => {
            wanted.push(1);
            wanted.extend(ip.octets());
        }
        Ok(IpAddr::V6(ip)) => {
            wanted.push(4);
            wanted.extend(ip.octets());
        }
        Err(_) => {
            wanted.push(3);
            wanted.extend(counted(host)?);
        }
    }
    wanted.extend(port.to_be_bytes());
    stream.write_all(&wanted).await?;
    let mut answer = [0; 4];
    stream.read_exact(&mut answer).await?;
    let [version, result, _, kind] = answer;
    if version != VERSION {
        return Err(says("it does not speak SOCKS5"));
    }
    if result != 0 {
        return Err(says(match result {
            2 => "it does not allow this connection",
            3 => "it finds no way to the network",
            4 => "it does not reach the server",
            5 => "the server does not accept connections on this port",
            6 => "the server did not answer in time",
            _ => "it could not connect",
        }));
    }
    // Where it connects from is of no use, but has to be read.
    let length = match kind {
        1 => 4,
        3 => stream.read_u8().await?.into(),
        4 => 16,
        _ => return Err(says("it does not speak SOCKS5")),
    };
    let mut rest = vec![0; length + 2];
    stream.read_exact(&mut rest).await?;
    Ok(())
}

async fn http(
    stream: &mut (impl Line + ?Sized),
    login: Login<'_>,
    host: &str,
    port: u16,
) -> Result<(), Refusal> {
    let place = if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    let mut wanted = Zeroizing::new(format!("CONNECT {place} HTTP/1.1\r\nHost: {place}\r\n"));
    if let Some((user, secret)) = login {
        let both = Zeroizing::new(format!("{user}:{}", secret.text()));
        let coded = Zeroizing::new(base64(both.as_bytes()));
        wanted.push_str("Proxy-Authorization: Basic ");
        wanted.push_str(&coded);
        wanted.push_str("\r\n");
    }
    wanted.push_str("\r\n");
    stream.write_all(wanted.as_bytes()).await?;
    let mut answer = Vec::new();
    // One by one: what follows belongs to the server already.
    while !answer.ends_with(b"\r\n\r\n") {
        if answer.len() == ANSWER {
            return Err(says("its answer has no end"));
        }
        answer.push(stream.read_u8().await?);
    }
    let answer = String::from_utf8_lossy(&answer);
    let line = answer.lines().next().unwrap_or_default();
    let mut words = line.splitn(2, ' ');
    let is_http = words.next().is_some_and(|word| word.starts_with("HTTP/1."));
    let said = words.next().unwrap_or_default().trim();
    match said.get(..3) {
        Some(code) if is_http && code.starts_with('2') => Ok(()),
        Some("407") if is_http => Err(Refusal::Login),
        Some(_) if is_http => Err(Refusal::Says(format!("it says {}", harmless(said)))),
        _ => Err(says("it does not speak HTTP")),
    }
}

fn base64(bytes: &[u8]) -> String {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for three in bytes.chunks(3) {
        let byte = |ix: usize| u32::from(three.get(ix).copied().unwrap_or(0));
        let all = byte(0) << 16 | byte(1) << 8 | byte(2);
        for ix in 0..4 {
            let letter = LETTERS[(all >> (18 - 6 * ix) & 63) as usize];
            text.push(if ix > three.len() { '=' } else { letter.into() });
        }
    }
    text
}

#[cfg(test)]
mod tests {
    #[test]
    fn letters_are_coded_as_everywhere() {
        let coded = ["", "f", "fo", "foo", "foobar"].map(|text| super::base64(text.as_bytes()));
        assert_eq!(coded, ["", "Zg==", "Zm8=", "Zm9v", "Zm9vYmFy"]);
    }
}
