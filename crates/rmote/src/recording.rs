//! Writes what programs say into a file, as text that people can read.

use std::{
    fs::File,
    io::{self, BufWriter, Write as _},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, SyncSender, TryRecvError, TrySendError, sync_channel},
    },
    thread,
};

/// Pieces that wait for the disk. The screen never does.
const PIECES: usize = 1024;

pub struct Recording {
    pieces: SyncSender<Vec<u8>>,
    path: PathBuf,
    /// A part is missing, and somebody has said so.
    has_gap: AtomicBool,
    tell: Arc<dyn Fn(String) + Send + Sync>,
}

impl Recording {
    /// Goes on at the end of the file. `tell` hears once why it does not work.
    pub fn start(path: PathBuf, tell: impl Fn(String) + Send + Sync + 'static) -> Self {
        let (pieces, waiting) = sync_channel(PIECES);
        let tell: Arc<dyn Fn(String) + Send + Sync> = Arc::new(tell);
        let (file, teller) = (path.clone(), tell.clone());
        let work = move || {
            if let Err(error) = write(&file, &waiting) {
                teller(format!("{} is not written: {error}", file.display()));
            }
        };
        if let Err(error) = thread::Builder::new()
            .name("rmote-log".to_owned())
            .spawn(work)
        {
            tell(format!("{} is not written: {error}", path.display()));
        }
        Self {
            pieces,
            path,
            has_gap: AtomicBool::new(false),
            tell,
        }
    }

    pub fn add(&self, bytes: &[u8]) {
        if let Err(TrySendError::Full(_)) = self.pieces.try_send(bytes.to_vec())
            && !self.has_gap.swap(true, Ordering::Relaxed)
        {
            let path = self.path.display();
            (self.tell)(format!("The disk is too slow: a part is missing in {path}"));
        }
    }
}

fn write(path: &Path, waiting: &Receiver<Vec<u8>>) -> io::Result<()> {
    let file = File::options().append(true).create(true).open(path)?;
    let mut file = BufWriter::new(file);
    let mut plain = Plain::default();
    loop {
        let piece = match waiting.try_recv() {
            Ok(piece) => piece,
            Err(TryRecvError::Empty) => {
                // Whoever looks into the file finds everything up to now.
                file.flush()?;
                match waiting.recv() {
                    Ok(piece) => piece,
                    Err(_) => return Ok(()),
                }
            }
            Err(TryRecvError::Disconnected) => return file.flush(),
        };
        file.write_all(&plain.text(&piece))?;
    }
}

/// Leaves out what is meant for the screen only: colours, titles, places.
#[derive(Default)]
struct Plain(State);

#[derive(Clone, Copy, Default)]
enum State {
    #[default]
    Text,
    Escape,
    /// `ESC (`, and one more.
    Skip,
    /// `ESC [`, until a letter.
    Order,
    /// `ESC ]` and others, until `BEL` or `ESC \`.
    Command,
}

impl Plain {
    fn text(&mut self, bytes: &[u8]) -> Vec<u8> {
        let mut text = Vec::with_capacity(bytes.len());
        for byte in bytes {
            self.0 = match (self.0, *byte) {
                (State::Command, 0x07) => State::Text,
                (_, 0x1b) => State::Escape,
                (State::Command, _) => State::Command,
                (State::Text, 0x20.. | b'\n' | b'\t') => {
                    text.push(*byte);
                    State::Text
                }
                (State::Escape, b'[') => State::Order,
                (State::Escape, b']' | b'P' | b'X' | b'^' | b'_') => State::Command,
                (State::Escape, 0x20..=0x2f) => State::Skip,
                (State::Order, 0x20..=0x3f) => State::Order,
                _ => State::Text,
            };
        }
        text
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]
mod tests {
    use std::{
        fs,
        sync::Mutex,
        time::{Duration, Instant},
    };

    use super::*;

    fn until(what: &str, is_so: impl Fn() -> bool) {
        let start = Instant::now();
        while !is_so() {
            assert!(start.elapsed() < Duration::from_secs(10), "{what}");
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn only_text_is_written_and_the_file_goes_on() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("log.txt");
        let bytes = "\x1b]0;title\x07$ \x1b[1;31mпривет\x1b[0m\r\n\x1b(B\x1b]7;x\x1b\\a\tb\x07\r\n"
            .as_bytes();
        for size in [1, 7, bytes.len()] {
            let recording = Recording::start(path.clone(), |why| panic!("{why}"));
            bytes.chunks(size).for_each(|piece| recording.add(piece));
        }
        let wanted = "$ привет\na\tb\n".repeat(3);
        until("the text", || {
            fs::read_to_string(&path).is_ok_and(|text| text.len() == wanted.len())
        });
        assert_eq!(fs::read_to_string(&path).unwrap(), wanted);
    }

    /// `cargo test -p rmote --release --lib recording -- --ignored --nocapture`
    #[test]
    #[ignore = "a measurement, for a release build"]
    #[allow(
        clippy::print_stdout,
        clippy::cast_precision_loss,
        reason = "the number is what it is for"
    )]
    fn measure() {
        const PIECE: usize = 16 * 1024;
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("log.txt");
        let line = b"\x1b[32mok\x1b[0m a line as programs print them, with a colour\r\n";
        let piece: Vec<u8> = line.iter().copied().cycle().take(PIECE).collect();
        let start = Instant::now();
        let (pieces, waiting) = sync_channel(PIECES);
        let writer = thread::spawn(move || write(&path, &waiting));
        (0..8_000).for_each(|_| pieces.send(piece.clone()).unwrap());
        drop(pieces);
        writer.join().unwrap().unwrap();
        let speed = (8_000 * PIECE) as f64 / 1e6 / start.elapsed().as_secs_f64();
        println!("recording: {speed:.0} MB/s");
    }

    #[test]
    fn it_says_once_that_it_does_not_work() {
        let folder = tempfile::tempdir().unwrap();
        let said = Arc::new(Mutex::new(Vec::new()));
        let notes = said.clone();
        // A folder is no file.
        let recording = Recording::start(folder.path().to_owned(), move |why| {
            notes.lock().unwrap().push(why);
        });
        until("a word", || !said.lock().unwrap().is_empty());
        (0..5_000).for_each(|_| recording.add(b"text"));
        assert_eq!(said.lock().unwrap().len(), 1);
        assert!(said.lock().unwrap()[0].contains("is not written"));
    }
}
