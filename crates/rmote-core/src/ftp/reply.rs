//! What a server says: a number, and words for people.

use crate::shown;

/// A line that is longer, or an answer, is not one of FTP.
const LINE: usize = 16 * 1024;
const ANSWER: usize = 256 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Reply {
    pub(crate) code: u16,
    /// Without the number in front, where there was one.
    pub(crate) lines: Vec<Vec<u8>>,
}

/// Puts the answers together from pieces.
#[derive(Default)]
pub(crate) struct Reading {
    bytes: Vec<u8>,
    /// How far there is no end of a line.
    seen: usize,
    open: Option<Reply>,
    size: usize,
}

/// This is no server of FTP.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Nonsense;

impl Reading {
    pub(crate) fn push(&mut self, bytes: &[u8]) {
        self.bytes.extend_from_slice(bytes);
    }

    /// Something has come that belongs to no answer yet.
    pub(crate) fn is_empty(&self) -> bool {
        self.bytes.is_empty() && self.open.is_none()
    }

    /// The next answer, as soon as all of it is there.
    pub(crate) fn next(&mut self) -> Result<Option<Reply>, Nonsense> {
        loop {
            let rest = &self.bytes[self.seen..];
            let Some(end) = rest.iter().position(|byte| *byte == b'\n') else {
                self.seen = self.bytes.len();
                return if self.seen > LINE {
                    Err(Nonsense)
                } else {
                    Ok(None)
                };
            };
            let mut line: Vec<u8> = self.bytes.drain(..=self.seen + end).collect();
            self.seen = 0;
            line.pop();
            line.pop_if(|byte| *byte == b'\r');
            self.size += line.len();
            if self.size > ANSWER {
                return Err(Nonsense);
            }
            let head = head(&line);
            let is_last = match (&mut self.open, head) {
                (None, None) if line.is_empty() => continue,
                (None, None) => return Err(Nonsense),
                (None, Some((code, goes_on))) => {
                    let lines = vec![line.split_off(line.len().min(4))];
                    self.open = Some(Reply { code, lines });
                    !goes_on
                }
                (Some(open), Some((code, goes_on))) if code == open.code => {
                    open.lines.push(line.split_off(line.len().min(4)));
                    !goes_on
                }
                (Some(open), _) => {
                    open.lines.push(line);
                    false
                }
            };
            if is_last {
                self.size = 0;
                return Ok(self.open.take());
            }
        }
    }
}

/// The number, and whether more lines follow.
fn head(line: &[u8]) -> Option<(u16, bool)> {
    let (number, rest) = line.split_at_checked(3)?;
    if !number.iter().all(u8::is_ascii_digit) || !(b'1'..=b'6').contains(&number[0]) {
        return None;
    }
    let code = number
        .iter()
        .fold(0, |sum, digit| sum * 10 + u16::from(digit - b'0'));
    match rest.first() {
        None | Some(b' ') => Some((code, false)),
        Some(b'-') => Some((code, true)),
        Some(_) => None,
    }
}

impl Reply {
    /// It did what it was asked to.
    pub(crate) fn is_fine(&self) -> bool {
        (200..300).contains(&self.code)
    }

    /// It does not know such a command.
    pub(crate) fn is_unknown(&self) -> bool {
        matches!(self.code, 500 | 501 | 502 | 504)
    }

    /// In one line, without anything that could play tricks.
    pub(crate) fn text(&self) -> String {
        let lines = self.lines.iter().map(|line| shown(line.trim_ascii()));
        let lines: Vec<_> = lines.filter(|line| !line.is_empty()).collect();
        lines.join(" ").chars().take(500).collect()
    }

    /// The port of `227 … (10,0,0,1,4,210)`. Where it is said to be does not count.
    pub(crate) fn passive(&self) -> Option<u16> {
        let text = self.lines.last()?;
        let numbers = text
            .split(|byte| !byte.is_ascii_digit() && *byte != b',')
            .map(|part| part.split(|byte| *byte == b',').collect::<Vec<_>>())
            .find(|numbers| numbers.len() == 6)?;
        let number = |ix: usize| std::str::from_utf8(numbers[ix]).ok()?.parse::<u8>().ok();
        let port = u16::from_be_bytes([number(4)?, number(5)?]);
        (port != 0).then_some(port)
    }

    /// The port of `229 … (|||1234|)`.
    pub(crate) fn extended(&self) -> Option<u16> {
        let text = self.lines.last()?;
        let start = text.iter().position(|byte| *byte == b'(')?;
        let inside = &text[start + 1..];
        let sign = *inside.first()?;
        let inside = inside.strip_prefix(&[sign, sign, sign])?;
        let end = inside.iter().position(|byte| *byte == sign)?;
        let port = std::str::from_utf8(&inside[..end]).ok()?.parse().ok();
        port.filter(|port| *port != 0)
    }

    /// The folder of `257 "/home/me" is …`. A quotation mark inside is written twice.
    pub(crate) fn folder(&self) -> Option<Vec<u8>> {
        let text = self.lines.last()?;
        let start = text.iter().position(|byte| *byte == b'"')?;
        let mut folder = Vec::new();
        let mut rest = text[start + 1..].iter().peekable();
        while let Some(byte) = rest.next() {
            if *byte == b'"' && rest.next_if(|next| **next == b'"').is_none() {
                return (!folder.is_empty()).then_some(folder);
            }
            folder.push(*byte);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(text: &[u8]) -> Vec<Reply> {
        let mut reading = Reading::default();
        let mut replies = Vec::new();
        // However it is cut.
        for piece in text.chunks(3) {
            reading.push(piece);
            while let Some(reply) = reading.next().unwrap() {
                replies.push(reply);
            }
        }
        assert!(reading.is_empty());
        replies
    }

    fn one(text: &str) -> Reply {
        let mut all = all(format!("{text}\r\n").as_bytes());
        assert_eq!(all.len(), 1);
        all.remove(0)
    }

    #[test]
    fn answers_are_put_together() {
        let said =
            all(b"220 Hi\r\n211-Features:\r\n MDTM\r\n 211 not the end\r\n211 End\r\n230\r\n");
        let codes: Vec<_> = said.iter().map(|reply| reply.code).collect();
        assert_eq!(codes, [220, 211, 230]);
        assert_eq!(said[1].lines.len(), 4);
        assert_eq!(said[1].lines[1], b" MDTM");
        assert_eq!(said[1].text(), "Features: MDTM 211 not the end End");
    }

    #[test]
    fn a_number_in_every_line_is_no_end() {
        let said = one("230-Welcome\r\n230-to us\r\n230 Go on");
        assert_eq!(said.text(), "Welcome to us Go on");
        // Another number in between belongs to the words.
        assert_eq!(one("230-a\r\n999 b\r\n230 c").lines.len(), 3);
    }

    #[test]
    fn other_servers_are_none_of_ftp() {
        let of = |text: &[u8]| {
            let mut reading = Reading::default();
            for piece in text.chunks(4096) {
                reading.push(piece);
                if let Some(reply) = reading.next()? {
                    return Ok(Some(reply));
                }
            }
            Ok(None)
        };
        assert_eq!(of(b"SSH-2.0-OpenSSH_9.6\r\n"), Err(Nonsense));
        assert_eq!(of(b"HTTP/1.1 400 Bad Request\r\n"), Err(Nonsense));
        assert_eq!(of(&vec![b'2'; LINE + 1]), Err(Nonsense));
        // Without an end.
        let endless = [b"220-a\r\n".to_vec(), b"b\r\n".repeat(ANSWER)].concat();
        assert_eq!(of(&endless), Err(Nonsense));
    }

    #[test]
    fn it_tells_the_port() {
        let passive = |text| one(text).passive();
        assert_eq!(
            passive("227 Entering Passive Mode (10,0,0,1,4,210)."),
            Some(1234)
        );
        assert_eq!(passive("227 Entering 10,0,0,1,0,21"), Some(21));
        assert_eq!(passive("227 (10,0,0,1,4,999)"), None);
        assert_eq!(passive("227 (10,0,0,1)"), None);
        assert_eq!(passive("227 (1,1,1,1,0,0)"), None);
        let extended = |text| one(text).extended();
        assert_eq!(
            extended("229 Entering Extended Passive Mode (|||6446|)"),
            Some(6446)
        );
        assert_eq!(extended("229 (!!!7!)"), Some(7));
        assert_eq!(extended("229 (|||70000|)"), None);
        assert_eq!(extended("229 ("), None);
    }

    #[test]
    fn it_tells_the_folder() {
        assert_eq!(one("257 \"/a b\" is it").folder().unwrap(), b"/a b");
        assert_eq!(one("257 \"/a\"\"b\"").folder().unwrap(), b"/a\"b");
        assert_eq!(one("257 \"/a").folder(), None);
        assert_eq!(one("257 nothing").folder(), None);
    }
}
