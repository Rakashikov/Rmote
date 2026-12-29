//! Real programs in real consoles.
#![allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]

use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

use async_channel::{Receiver, TryRecvError};
use rmote_core::{Error, Program, Said, Shell, programs};

const PATIENCE: Duration = Duration::from_secs(10);

fn program(file: &str, args: &[&str]) -> Program {
    Program {
        name: file.to_owned(),
        file: PathBuf::from(file),
        args: args.iter().map(ToString::to_string).collect(),
    }
}

/// Reads as a terminal does, which means that it answers.
struct Reader {
    shell: Shell,
    said: Receiver<Said>,
    text: String,
}

impl Reader {
    fn start(file: &str, args: &[&str]) -> Self {
        let (shell, said) = Shell::start(&program(file, args), 80, 25, None).unwrap();
        Self {
            shell,
            said,
            text: String::new(),
        }
    }

    /// What comes next, or `None` when there will be nothing any more.
    fn next(&mut self) -> Option<Said> {
        let start = Instant::now();
        loop {
            match self.said.try_recv() {
                Ok(said) => {
                    if let Said::Bytes(bytes) = &said {
                        let text = String::from_utf8_lossy(bytes);
                        // The console asks where the cursor is before it begins.
                        if text.contains("\x1b[6n") {
                            self.shell.write(b"\x1b[1;1R".to_vec()).unwrap();
                        }
                        self.text.push_str(&text);
                    }
                    return Some(said);
                }
                Err(TryRecvError::Closed) => return None,
                Err(TryRecvError::Empty) => {}
            }
            assert!(
                start.elapsed() < PATIENCE,
                "nothing came after {:?}",
                self.text
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn until(&mut self, wanted: &str) {
        while !self.text.contains(wanted) {
            assert!(
                self.next().is_some(),
                "ended without {wanted}: {:?}",
                self.text
            );
        }
    }

    fn end(&mut self) -> Option<u32> {
        loop {
            if let Said::Ended { code } = self.next().unwrap() {
                assert_eq!(self.next(), None, "nothing comes after the end");
                return code;
            }
        }
    }
}

#[test]
fn what_a_program_prints_arrives() {
    let mut reader = Reader::start("cmd.exe", &["/c", "echo hello"]);
    assert_eq!(reader.end(), Some(0));
    assert!(reader.text.contains("hello"), "{:?}", reader.text);
}

#[test]
fn the_exit_code_arrives_after_all_output() {
    let mut reader = Reader::start("cmd.exe", &["/c", "echo last& exit 3"]);
    assert_eq!(reader.end(), Some(3));
    assert!(reader.text.contains("last"), "{:?}", reader.text);
}

#[test]
fn what_is_typed_arrives() {
    let mut reader = Reader::start("cmd.exe", &[]);
    reader.until(">");
    reader.shell.write(b"echo %OS%\r".to_vec()).unwrap();
    reader.until("Windows_NT");
}

#[test]
fn the_program_learns_its_size() {
    let mut reader = Reader::start("cmd.exe", &[]);
    reader.until(">");
    reader.shell.resize(97, 31).unwrap();
    reader.shell.write(b"mode con\r".to_vec()).unwrap();
    reader.until("97");
}

#[test]
fn a_program_that_does_not_exist_says_so() {
    match Shell::start(&program("no-such-shell.exe", &[]), 80, 25, None) {
        Err(Error::NotStarted { name, reason }) => {
            assert_eq!(name, "no-such-shell.exe");
            assert!(!reason.is_empty());
        }
        Err(error) => panic!("another error: {error}"),
        Ok(_) => panic!("it started"),
    }
}

fn is_running(process: u32) -> bool {
    let filter = format!("PID eq {process}");
    let list = std::process::Command::new("tasklist")
        .args(["/fo", "csv", "/nh", "/fi", &filter])
        .output()
        .unwrap();
    String::from_utf8_lossy(&list.stdout).contains(&format!("\"{process}\""))
}

#[test]
fn dropping_the_shell_ends_the_program() {
    let mut reader = Reader::start("cmd.exe", &["/c", "ping -t 127.0.0.1"]);
    reader.until("127.0.0.1");
    let process = reader.shell.process().unwrap();
    assert!(is_running(process));
    let start = Instant::now();
    drop(reader);
    assert!(
        start.elapsed() < Duration::from_secs(1),
        "{:?}",
        start.elapsed()
    );
    while is_running(process) {
        assert!(start.elapsed() < PATIENCE, "it still runs");
    }
}

#[test]
fn a_reader_that_is_slow_slows_the_program() {
    // Without a limit this would fill the memory.
    let mut reader = Reader::start(
        "cmd.exe",
        &["/c", "for /l %i in (1,0,2) do @echo filling the memory"],
    );
    reader.until("filling");
    std::thread::sleep(Duration::from_secs(2));
    assert!(reader.said.len() <= 16);
    // And it can still be ended while nobody reads.
    let start = Instant::now();
    drop(reader);
    assert!(
        start.elapsed() < Duration::from_secs(1),
        "{:?}",
        start.elapsed()
    );
}

#[test]
fn the_shells_of_windows_are_found() {
    let names: Vec<_> = programs().into_iter().map(|program| program.name).collect();
    assert_eq!(names[..2], ["PowerShell", "Command Prompt"]);
}
