//! Plays the tmux of a server, as far as RMote uses it. Its shells outlive the connections.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

use russh::{Channel, ChannelMsg, server::Msg};
use tokio::sync::mpsc;

/// What one session has.
pub struct Window {
    /// Whole lines, and the one with the cursor.
    pub text: String,
    pub is_full_screen: bool,
    pub typed: String,
    pub sizes: Vec<String>,
    looks: Option<mpsc::UnboundedSender<Vec<u8>>>,
}

#[derive(Default)]
pub struct Tmux {
    pub windows: BTreeMap<String, Window>,
    /// The scripts that have begun one.
    pub scripts: Vec<String>,
    /// None of them lets itself be ended.
    pub is_stubborn: bool,
}

pub type Tmuxes = Arc<Mutex<Tmux>>;

fn pack(text: &str) -> String {
    let one = |byte: u8| match byte {
        b'\\' | 0..32 => format!("\\{byte:03o}").into_bytes(),
        _ => vec![byte],
    };
    String::from_utf8(text.bytes().flat_map(one).collect()).unwrap()
}

impl Tmux {
    /// A program writes, whether somebody looks or not.
    pub fn write(&mut self, name: &str, text: &str) {
        let window = self.windows.get_mut(name).unwrap();
        window.text += text;
        if let Some(looks) = &window.looks {
            let _ = looks.send(format!("%output %1 {}\n", pack(text)).into_bytes());
        }
    }

    pub fn exit(&mut self, name: &str) {
        self.leave(name, "%exit\n");
        self.windows.remove(name);
    }

    /// Lets go of whoever looks, with this word. The programs stay.
    pub fn leave(&mut self, name: &str, word: &str) {
        let looks = self.windows.get_mut(name).and_then(|it| it.looks.take());
        if let Some(looks) = looks {
            let _ = looks.send(word.as_bytes().to_vec());
        }
    }
}

fn between<'a>(text: &'a str, start: &str, end: &str) -> Option<&'a str> {
    let rest = &text[text.find(start)? + start.len()..];
    Some(&rest[..rest.find(end)?])
}

/// Whether the command is about it. Answers those that ask only, and becomes the others.
pub async fn run(
    channel: Channel<Msg>,
    command: &str,
    tmux: Tmuxes,
    says: Option<&'static str>,
    prompt: &'static str,
) {
    let mut channel = channel;
    if command.contains("list-sessions") {
        let mut list = "1000\n".to_owned();
        for (name, window) in &tmux.lock().unwrap().windows {
            let is_taken = u8::from(window.looks.is_some());
            list += &format!("{name}|{is_taken}|400|940|bash|/srv\n");
        }
        let _ = channel.data_bytes(list.into_bytes()).await;
        let _ = channel.close().await;
        return;
    }
    if let Some(name) = between(command, "kill-session -t '\\''=", "'\\''")
        .or_else(|| between(command, "kill-session -t '=", "'"))
    {
        let is_there = tmux.lock().unwrap().windows.contains_key(name);
        let is_stubborn = tmux.lock().unwrap().is_stubborn;
        if is_there && !is_stubborn {
            tmux.lock().unwrap().exit(name);
            let _ = channel.data_bytes(b"done\n".to_vec()).await;
        }
        let _ = channel.close().await;
        return;
    }
    if let Some(says) = says {
        let _ = channel.data_bytes(says.as_bytes().to_vec()).await;
        let _ = channel.close().await;
        return;
    }
    let name = between(command, "new-session -s ", " ").unwrap().to_owned();
    let (tell, mut told) = mpsc::unbounded_channel();
    let is_back = {
        let mut tmux = tmux.lock().unwrap();
        tmux.scripts.push(command.to_owned());
        let is_back = command.contains("has-session") && tmux.windows.contains_key(&name);
        tmux.leave(&name, "%exit detached (from session x)\n");
        let window = tmux.windows.entry(name.clone()).or_insert_with(|| Window {
            text: String::new(),
            is_full_screen: false,
            typed: String::new(),
            sizes: Vec::new(),
            looks: None,
        });
        window.looks = Some(tell);
        is_back
    };
    let word = if is_back {
        "rmote-back\n"
    } else {
        "rmote-new\n"
    };
    let hello = format!("Welcome!\n{word}%begin 1 1 0\n%end 1 1 0\n%session-changed $0 x\n");
    let _ = channel.data_bytes(hello.into_bytes()).await;
    if !is_back {
        let above = command.matches("\\\\'n").count();
        tmux.lock()
            .unwrap()
            .write(&name, &("\r\n".repeat(above) + prompt));
    }
    let (mut heard, mut number) = (String::new(), 1);
    loop {
        let message = tokio::select! {
            Some(said) = told.recv() => {
                let is_over = said.starts_with(b"%exit");
                let _ = channel.data_bytes(said).await;
                if is_over {
                    break;
                }
                continue;
            }
            message = channel.wait() => message,
        };
        match message {
            Some(ChannelMsg::Data { data }) => heard += &String::from_utf8_lossy(&data),
            Some(ChannelMsg::Close) | None => {
                let mut tmux = tmux.lock().unwrap();
                if let Some(window) = tmux.windows.get_mut(&name) {
                    window.looks = None;
                }
                return;
            }
            Some(_) => continue,
        }
        while let Some(end) = heard.find('\n') {
            let line: String = heard.drain(..=end).collect();
            for command in line.trim().split(" ; ") {
                number += 1;
                let answer = answer(command, &name, &tmux);
                let text = format!("%begin 1 {number} 1\n{answer}%end 1 {number} 1\n");
                let _ = channel.data_bytes(text.into_bytes()).await;
            }
        }
    }
    let _ = channel.close().await;
}

fn answer(command: &str, name: &str, tmux: &Tmuxes) -> String {
    let mut tmux = tmux.lock().unwrap();
    let Some(window) = tmux.windows.get_mut(name) else {
        return String::new();
    };
    let rows = 24;
    let lines: Vec<String> = window.text.split("\r\n").map(str::to_owned).collect();
    let above = lines.len().saturating_sub(rows);
    let mut screen = lines[above..].to_vec();
    let cursor = (screen.last().unwrap().chars().count(), screen.len() - 1);
    screen.resize(rows, String::new());
    let all = |lines: &[String]| lines.iter().map(|it| format!("{it}\n")).collect::<String>();
    if command.starts_with("display-message") {
        let full = u8::from(window.is_full_screen);
        let (x, y) = cursor;
        return format!("%1|{full}|{x}|{y}|1|0|0|0|0|0|0|0|23|24|{above}|0|1\n");
    }
    if let Some(size) = command.strip_prefix("refresh-client -C ") {
        window.sizes.push(size.to_owned());
    } else if command.contains("-a -q") {
        return if window.is_full_screen {
            all(&screen)
        } else {
            String::new()
        };
    } else if command.contains("-S 0") {
        return if window.is_full_screen {
            "~\n~\n".to_owned()
        } else {
            all(&screen)
        };
    } else if command.starts_with("capture-pane") {
        let above = all(&lines[..above]);
        return if window.is_full_screen {
            above
        } else {
            above + &all(&screen)
        };
    } else if let Some(keys) = command.strip_prefix("send-keys -t %1 -H ") {
        let bytes = keys
            .split(' ')
            .map(|it| u8::from_str_radix(it, 16).unwrap());
        let typed = String::from_utf8(bytes.collect()).unwrap();
        type_letters(name, &mut tmux, &typed);
    }
    String::new()
}

fn type_letters(name: &str, tmux: &mut Tmux, letters: &str) {
    for letter in letters.chars() {
        tmux.windows.get_mut(name).unwrap().typed.push(letter);
        if letter != '\r' {
            tmux.write(name, &letter.to_string());
            continue;
        }
        let typed = &tmux.windows[name].typed;
        let line = typed.trim_end().rsplit('\r').next().unwrap().to_owned();
        let said = line.strip_prefix("echo ").map(|it| format!("{it}\r\n"));
        tmux.write(name, &format!("\r\n{}$ ", said.unwrap_or_default()));
        if line == "exit" {
            tmux.exit(name);
            break;
        }
    }
}
