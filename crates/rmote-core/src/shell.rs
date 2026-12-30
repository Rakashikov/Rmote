//! A shell, wherever it runs: bytes in, bytes out. Here are the ones in a console of Windows.

use std::{
    env,
    io::{self, Read, Write},
    os::windows::process::CommandExt as _,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex, PoisonError, mpsc},
    thread,
};

use async_channel::{Receiver, Sender};
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};
use serde::{Deserialize, Serialize};

use crate::{
    Helper, Picture, Wsl, completion::Pipe, hook::hook_from_start, remote::Remote, session::net,
};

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

    /// Begins with the usual shell of its system, and not with a command.
    pub fn has_own_shell(&self) -> bool {
        self.is_wsl() && !self.args.iter().any(|arg| arg == "-e")
    }

    /// Something else in the same system, for the same user and without a window.
    fn beside(&self, args: &[&str]) -> Option<Command> {
        if !self.is_wsl() {
            return None;
        }
        let mut command = Command::new(&self.file);
        for pair in self.args.chunks(2) {
            match pair {
                [option, value] if option == "-d" || option == "-u" => {
                    command.args([option, value]);
                }
                _ => break,
            }
        }
        command.args(["--cd", "~", "-e"]).args(args);
        command.creation_flags(CREATE_NO_WINDOW);
        Some(command)
    }

    /// Somebody there who knows what a command line can go on with.
    pub fn helper(&self) -> impl Future<Output = Option<Helper>> + Send + use<> {
        let program = self.clone();
        let begun = net().filter(|_| self.is_wsl()).map(|net| {
            net.spawn(Helper::begin(Box::new(move || {
                let program = program.clone();
                Box::pin(async move { program.pipe() })
            })))
        });
        async move { begun?.await.ok().flatten() }
    }

    fn pipe(&self) -> Option<Pipe> {
        let mut command = self.beside(&["bash", "--norc", "--noprofile"])?;
        command.stdin(Stdio::piped()).stdout(Stdio::piped());
        let mut child = command.stderr(Stdio::null()).spawn().ok()?;
        let (mut input, mut output) = (child.stdin.take()?, child.stdout.take()?);
        let (to, mut asks) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
        let (tell, from) = tokio::sync::mpsc::channel(16);
        thread::spawn(move || {
            while let Some(ask) = asks.blocking_recv() {
                if input.write_all(&ask).and_then(|()| input.flush()).is_err() {
                    break;
                }
            }
            // Whatever hangs there must not stay.
            drop(input);
            let _ = child.kill();
            let _ = child.wait();
        });
        thread::spawn(move || {
            let mut piece = [0; 8 * 1024];
            while let Ok(length @ 1..) = output.read(&mut piece) {
                if tell.blocking_send(piece[..length].to_vec()).is_err() {
                    break;
                }
            }
        });
        Some(Pipe { to, from })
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
    /// Comes instead of the end as well: somebody else goes on with this session.
    Taken,
    /// Comes instead of the end, too: tmux did not want to wait for us. The session goes on, and we
    /// can go back at once.
    Behind,
    /// The session that was meant is gone. What follows is a new one.
    Anew,
    /// It is as it was left. What follows comes after this.
    Back(Box<Picture>),
    /// It will end together with the connection, and why.
    NotKept(String),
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
        // With it a bash in a system of Linux marks its commands.
        word: Option<&str>,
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
            .spawn_command(command(program, word))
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

fn command(program: &Program, word: Option<&str>) -> CommandBuilder {
    let mut command = CommandBuilder::new(&program.file);
    command.args(&program.args);
    if let Some(home) = env::home_dir() {
        command.cwd(home);
    }
    command.env("TERM", "xterm-256color");
    command.env("COLORTERM", "truecolor");
    // Names that Windows passes on to Linux.
    let mut names = vec!["COLORTERM".to_owned()];
    if let Some(word) = word.filter(|_| program.has_own_shell()) {
        for (name, value) in hook_from_start(word) {
            command.env(name, value);
            names.push(name.to_owned());
        }
    }
    names.extend(env::var("WSLENV").ok().filter(|shared| !shared.is_empty()));
    command.env("WSLENV", names.join(":"));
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
#[allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]
mod tests {
    use super::*;

    #[test]
    fn wsl_is_asked_without_a_window() {
        let args = |program: &Program| {
            let command = program.beside(&["bash", "--norc"])?;
            let args = command
                .get_args()
                .map(|arg| arg.to_string_lossy().into_owned());
            Some(args.collect::<Vec<_>>().join(" "))
        };
        let own = Wsl {
            system: Some("My Linux".to_owned()),
            user: Some("root".to_owned()),
            folder: Some("/srv".to_owned()),
            command: None,
        };
        let mut program = Program::wsl(&own);
        assert!(program.has_own_shell());
        let wanted = "-d My Linux -u root --cd ~ -e bash --norc";
        assert_eq!(args(&program).as_deref(), Some(wanted));
        program = Program::wsl(&Wsl {
            command: Some("htop -d 5".to_owned()),
            ..own
        });
        assert!(!program.has_own_shell());
        assert_eq!(args(&program).as_deref(), Some(wanted));
        assert_eq!(
            args(&Program::wsl(&Wsl::default())).as_deref(),
            Some("--cd ~ -e bash --norc")
        );
    }

    #[test]
    fn only_a_shell_of_linux_begins_with_marks() {
        let marks = |program: &Program, word| {
            let command = command(program, word);
            let shared = command
                .get_env("WSLENV")
                .unwrap()
                .to_string_lossy()
                .into_owned();
            let has_hook = command.get_env("__RMOTE_HOOK").is_some();
            assert_eq!(
                shared.contains("COLORTERM:PROMPT_COMMAND:__RMOTE_HOOK"),
                has_hook
            );
            has_hook
        };
        let linux = Program::wsl(&Wsl::default());
        assert!(marks(&linux, Some("w0rd")) && !marks(&linux, None));
        assert!(!marks(&Program::powershell(), Some("w0rd")));
        let top = Wsl {
            command: Some("top".to_owned()),
            ..Wsl::default()
        };
        assert!(!marks(&Program::wsl(&top), Some("w0rd")));
    }

    #[test]
    fn powershell_is_left_alone() {
        let program = Program::powershell();
        assert!(!program.has_own_shell());
        assert!(program.beside(&["bash"]).is_none());
    }

    #[test]
    fn distributions_are_read_from_utf_16() {
        let list = "Ubuntu-24.04\r\ndocker-desktop\r\nМой Linux\r\n\r\n";
        let bytes: Vec<_> = list.encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert_eq!(distributions(&bytes), ["Ubuntu-24.04", "Мой Linux"]);
        assert_eq!(distributions(b""), [""; 0]);
    }
}
