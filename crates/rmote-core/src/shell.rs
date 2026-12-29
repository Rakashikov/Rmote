//! A shell, wherever it runs: bytes in, bytes out. Here are the ones in a console of Windows.

use std::{
    env,
    io::{self, Read, Write},
    os::windows::process::CommandExt as _,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex, PoisonError, mpsc},
    thread,
};

use async_channel::{Receiver, Sender};
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};
use serde::{Deserialize, Serialize};

use crate::{Wsl, remote::Remote};

/// So many pieces wait to be read. Then the program has to wait, too.
pub const PIECES: usize = 16;
pub const PIECE: usize = 64 * 1024;
/// Asking for the distributions must not flash a console.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Program {
    pub name: String,
    pub file: PathBuf,
    pub args: Vec<String>,
}

impl Program {
    fn new(name: &str, file: PathBuf, args: &[&str]) -> Self {
        Self {
            name: name.to_owned(),
            file,
            args: args.iter().map(ToString::to_string).collect(),
        }
    }

    /// Every part is an argument of its own, so spaces and quotes stay what they are.
    pub fn wsl(wsl: &Wsl) -> Self {
        let mut args = Vec::new();
        for (option, value) in [("-d", &wsl.system), ("-u", &wsl.user)] {
            if let Some(value) = value {
                args.extend([option, value]);
            }
        }
        args.extend(["--cd", wsl.folder.as_deref().unwrap_or("~")]);
        if let Some(command) = &wsl.command {
            args.extend(["-e", "sh", "-lc", command]);
        }
        let name = wsl.system.as_deref().unwrap_or("WSL");
        Self::new(name, system("wsl.exe"), &args)
    }

    pub fn is_wsl(&self) -> bool {
        self.file.ends_with("wsl.exe")
    }

    /// What a new tab starts.
    pub fn powershell() -> Self {
        let file = system(r"WindowsPowerShell\v1.0\powershell.exe");
        Self::new("PowerShell", file, &["-NoLogo"])
    }
}

/// A program of Windows by its whole path: one with the same name elsewhere must not be started.
fn system(file: &str) -> PathBuf {
    let root = env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    PathBuf::from(root).join("System32").join(file)
}

/// Opens a file as text.
pub fn edit(file: &Path) -> io::Result<()> {
    Command::new(system("notepad.exe")).arg(file).spawn()?;
    Ok(())
}

/// Windows asks with which program to open it.
pub fn choose_program(file: &Path) -> io::Result<()> {
    // It takes the rest of the line for the name, with the spaces and without quotes.
    Command::new(system("rundll32.exe"))
        .arg("shell32.dll,OpenAs_RunDLL")
        .raw_arg(file)
        .spawn()?;
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Said {
    Bytes(Vec<u8>),
    /// Comes after the last bytes, and nothing comes after it.
    Ended {
        code: Option<u32>,
    },
    /// The connection broke. Comes instead of the end, which nobody knows.
    Lost,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{name} did not start: {reason}")]
    NotStarted { name: String, reason: String },
    #[error("The program has ended")]
    Lost,
}

type Console = Arc<Mutex<Option<Box<dyn MasterPty + Send>>>>;

/// Nobody has to know whether it is here or on a server.
pub struct Shell(Place);

enum Place {
    Here(Local),
    There(Remote),
}

struct Local {
    input: mpsc::Sender<Vec<u8>>,
    /// Empty when the program has ended.
    console: Console,
    killer: Box<dyn ChildKiller + Send + Sync>,
    output: Sender<Said>,
    process: Option<u32>,
}

impl Shell {
    pub fn start(
        program: &Program,
        columns: u16,
        lines: u16,
    ) -> Result<(Self, Receiver<Said>), Error> {
        let failed = |reason: String| Error::NotStarted {
            name: program.name.clone(),
            reason,
        };
        let pair = native_pty_system()
            .openpty(size(columns, lines))
            .map_err(|error| failed(error.to_string()))?;
        let mut child = pair
            .slave
            .spawn_command(command(program))
            .map_err(|error| failed(error.root_cause().to_string()))?;
        drop(pair.slave);
        let mut from = pair
            .master
            .try_clone_reader()
            .map_err(|error| failed(error.to_string()))?;
        let mut to = pair
            .master
            .take_writer()
            .map_err(|error| failed(error.to_string()))?;
        let killer = child.clone_killer();
        let process = child.process_id();
        let console: Console = Arc::new(Mutex::new(Some(pair.master)));

        let (code_in, code_out) = mpsc::channel();
        let (output, said) = async_channel::bounded(PIECES);
        let (input, typed) = mpsc::channel::<Vec<u8>>();

        let ended = console.clone();
        thread::spawn(move || {
            let code = child.wait().ok().map(|status| status.exit_code());
            // Windows keeps the output open until the console is closed. This waits until everything
            // was read, so nobody else may need the lock for it.
            let console = ended.lock().unwrap_or_else(PoisonError::into_inner).take();
            drop(console);
            let _ = code_in.send(code);
        });
        let mouth = output.clone();
        thread::spawn(move || {
            let mut piece = vec![0; PIECE];
            // When nobody listens any more the rest is read all the same, or the console cannot close.
            while let Ok(length @ 1..) = from.read(&mut piece) {
                let _ = mouth.send_blocking(Said::Bytes(piece[..length].to_vec()));
            }
            let code = code_out.recv().ok().flatten();
            let _ = mouth.send_blocking(Said::Ended { code });
            mouth.close();
        });
        thread::spawn(move || {
            for bytes in typed {
                if to.write_all(&bytes).and_then(|()| to.flush()).is_err() {
                    break;
                }
            }
        });
        let shell = Local {
            input,
            console,
            killer,
            output,
            process,
        };
        Ok((Self(Place::Here(shell)), said))
    }

    /// Never waits for the program.
    pub fn write(&self, bytes: Vec<u8>) -> Result<(), Error> {
        match &self.0 {
            Place::Here(local) => local.input.send(bytes).map_err(|_| Error::Lost),
            Place::There(remote) => remote.write(bytes),
        }
    }

    pub fn resize(&self, columns: u16, lines: u16) -> Result<(), Error> {
        let local = match &self.0 {
            Place::Here(local) => local,
            Place::There(remote) => return remote.resize(columns, lines),
        };
        let console = local.console.lock().unwrap_or_else(PoisonError::into_inner);
        let console = console.as_ref().ok_or(Error::Lost)?;
        console
            .resize(size(columns, lines))
            .map_err(|_| Error::Lost)
    }

    /// Its number in Windows, if it runs there.
    pub fn process(&self) -> Option<u32> {
        match &self.0 {
            Place::Here(local) => local.process,
            Place::There(_) => None,
        }
    }
}

impl From<Remote> for Shell {
    fn from(remote: Remote) -> Self {
        Self(Place::There(remote))
    }
}

impl Drop for Local {
    fn drop(&mut self) {
        // The threads end by themselves: first the one that waits for the program, then the others.
        self.output.close();
        // It may have ended already.
        let _ = self.killer.kill();
    }
}

fn size(columns: u16, lines: u16) -> PtySize {
    PtySize {
        rows: lines,
        cols: columns,
        pixel_width: 0,
        pixel_height: 0,
    }
}

fn command(program: &Program) -> CommandBuilder {
    let mut command = CommandBuilder::new(&program.file);
    command.args(&program.args);
    if let Some(home) = env::home_dir() {
        command.cwd(home);
    }
    command.env("TERM", "xterm-256color");
    command.env("COLORTERM", "truecolor");
    // Names that Windows passes on to Linux.
    let shared = env::var("WSLENV").unwrap_or_default();
    command.env(
        "WSLENV",
        format!("COLORTERM:{shared}").trim_end_matches(':'),
    );
    command
}

/// The shells of this computer. Asks Windows for the distributions of Linux, which takes a moment: not
/// for the thread of the window.
pub fn programs() -> Vec<Program> {
    let mut programs = vec![
        Program::powershell(),
        Program::new("Command Prompt", system("cmd.exe"), &[]),
    ];
    let wsl = system("wsl.exe");
    let list = Command::new(&wsl)
        .args(["--list", "--quiet"])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    // Without WSL there is a program that only says how to install it, and fails.
    if let Ok(list) = list
        && list.status.success()
    {
        programs.extend(
            distributions(&list.stdout)
                .iter()
                .map(|name| Program::new(name, wsl.clone(), &["-d", name, "--cd", "~"])),
        );
    }
    programs
}

/// The names in what `wsl --list --quiet` prints, in UTF-16.
fn distributions(list: &[u8]) -> Vec<String> {
    let letters: Vec<_> = list
        .as_chunks()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect();
    String::from_utf16_lossy(&letters)
        .lines()
        .map(|line| line.trim_matches(['\u{feff}', '\0', ' ', '\r']))
        // Docker keeps its engine in one. There is no shell for people inside.
        .filter(|name| !name.is_empty() && !name.starts_with("docker-desktop"))
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distributions_are_read_from_utf_16() {
        let list = "Ubuntu-24.04\r\ndocker-desktop\r\nМой Linux\r\n\r\n";
        let bytes: Vec<_> = list.encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert_eq!(distributions(&bytes), ["Ubuntu-24.04", "Мой Linux"]);
        assert_eq!(distributions(b""), [""; 0]);
    }
}
