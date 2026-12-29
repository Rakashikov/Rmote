//! One line that makes a shell tell where its commands begin and how they end.
//!
//! The signs are the ones many terminals know, `OSC 133`, with a word of ours in each: only the shell
//! that got the line knows it, so nothing that a program prints is taken for a sign.

/// A shell that can be asked for signs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellKind {
    Bash,
    Zsh,
    Fish,
}

impl ShellKind {
    /// What a server is asked, beside the shell, to learn this.
    pub const QUESTION: &str = r#"echo "$SHELL"; bash --version"#;

    /// From the answer to `QUESTION`. Everything else is left alone.
    pub fn of(said: &str) -> Option<Self> {
        let mut lines = said.lines();
        match lines.next()?.trim().rsplit('/').next()? {
            "bash" => lines.any(is_new_bash).then_some(Self::Bash),
            "zsh" => Some(Self::Zsh),
            "fish" => Some(Self::Fish),
            _ => None,
        }
    }
}

/// `PS0` came with 4.4. Without it nobody tells where the output begins.
fn is_new_bash(line: &str) -> bool {
    let Some((_, version)) = line.split_once("bash, version ") else {
        return false;
    };
    let mut parts = version
        .split(|letter: char| !letter.is_ascii_digit())
        .map_while(|part| part.parse::<u32>().ok());
    (parts.next(), parts.next()) >= (Some(4), Some(4))
}

/// Nobody can guess it, so whoever knows it is the shell that was told.
pub fn new_word() -> Option<String> {
    let mut bytes = [0; 8];
    getrandom::fill(&mut bytes).ok()?;
    Some(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// The same for a shell that one has gone into, such as after `sudo -i`. Nobody can be asked which one
/// that is, so the line finds it out by itself.
pub fn hook_here(word: &str) -> String {
    let inside = |kind| {
        let line = hook(kind, word);
        line.trim().replace('\'', r"'\''")
    };
    format!(
        " if [ -n \"$BASH_VERSION\" ]; then eval '{}'; elif [ -n \"$ZSH_VERSION\" ]; then eval '{}'; fi\r",
        inside(ShellKind::Bash),
        inside(ShellKind::Zsh)
    )
}

/// What a bash begins with, so that nothing has to be typed. The console of Windows keeps a picture of
/// its own: a line that only RMote hides would come back in it.
pub(crate) fn hook_from_start(word: &str) -> [(&'static str, String); 2] {
    const FIRST: &str = r#"eval "$__RMOTE_HOOK""#;
    let line = hook(ShellKind::Bash, word);
    // What the user's own files have added to it stays. A bash inside of this one gets none of it.
    let all = format!(
        "export -n PROMPT_COMMAND; PROMPT_COMMAND=${{PROMPT_COMMAND/'{FIRST}'/:}}; \
         unset __RMOTE_HOOK; {}; __rmote_prompt",
        line.trim()
    );
    [("PROMPT_COMMAND", FIRST.to_owned()), ("__RMOTE_HOOK", all)]
}

/// What to type. Begins with a space, by which most shells keep it out of their history.
pub fn hook(kind: ShellKind, word: &str) -> String {
    let source = match kind {
        ShellKind::Bash => include_str!("hook.bash"),
        ShellKind::Zsh => include_str!("hook.zsh"),
        ShellKind::Fish => include_str!("hook.fish"),
    };
    let mut line = String::new();
    for part in source.lines().map(str::trim) {
        if !part.is_empty() && !part.starts_with('#') {
            line.push(' ');
            line.push_str(part);
        }
    }
    line.push('\r');
    line.replace("@WORD@", word)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [ShellKind; 3] = [ShellKind::Bash, ShellKind::Zsh, ShellKind::Fish];

    #[test]
    fn a_hook_is_one_line_and_begins_with_a_space() {
        for kind in ALL {
            let line = hook(kind, "w0rd");
            assert!(line.starts_with(' '), "{line}");
            assert!(line.ends_with('\r'), "{line}");
            let inside = &line[..line.len() - 1];
            assert!(!inside.contains(char::is_control), "{inside}");
            assert!(!inside.contains('#'), "{inside}");
            // More would not fit into what some terminals take at once.
            assert!(line.len() < 1500, "{}", line.len());
        }
    }

    #[test]
    fn the_word_is_in_every_mark() {
        for kind in ALL {
            let line = hook(kind, "w0rd");
            assert!(!line.contains("@WORD@"));
            // Only these two have a prompt at the right.
            let begins = match kind {
                ShellKind::Bash => "133;A;w0rd",
                ShellKind::Zsh | ShellKind::Fish => "133;A;r;w0rd",
            };
            for sign in [begins, "133;B;w0rd", "133;C;w0rd", "133;D;%s;w0rd"] {
                assert!(line.contains(sign), "{kind:?} {sign}");
            }
            let signs = line.matches("133;").count();
            assert_eq!(line.matches(";w0rd").count(), signs, "{kind:?}");
        }
    }

    #[test]
    fn a_bash_can_begin_with_its_marks() {
        let [(first, starts), (name, all)] = hook_from_start("w0rd");
        assert_eq!(first, "PROMPT_COMMAND");
        assert!(starts.contains(name) && all.contains(&starts));
        assert!(all.contains("133;A;w0rd") && !all.contains(char::is_control));
        // Neither the hook nor the way to it goes on to other shells.
        assert!(all.starts_with("export -n PROMPT_COMMAND;"));
        assert!(all.contains("unset __RMOTE_HOOK;"));
    }

    #[test]
    fn a_word_is_never_the_same() {
        let (one, other) = (new_word().unwrap(), new_word().unwrap());
        assert_ne!(one, other);
        assert!(one.len() == 16 && one.bytes().all(|byte| byte.is_ascii_hexdigit()));
    }

    #[test]
    fn a_line_for_any_shell_is_still_one_line() {
        let line = hook_here("w0rd");
        assert!(line.starts_with(' ') && line.ends_with('\r'));
        assert!(!line[..line.len() - 1].contains(char::is_control));
        // Every quote inside is closed, written and opened again.
        assert_eq!(line.replace(r"'\''", "").matches('\'').count(), 4);
    }

    #[test]
    fn an_old_bash_is_left_alone() {
        let said =
            |version: &str| format!("/bin/bash\nGNU bash, version {version}(1)-release (x)\n");
        for old in ["3.2.57", "4.2.46", "4.3.48"] {
            assert_eq!(ShellKind::of(&said(old)), None, "{old}");
        }
        for new in ["4.4.20", "5.0.17", "5.2.21", "10.1.0"] {
            assert_eq!(ShellKind::of(&said(new)), Some(ShellKind::Bash), "{new}");
        }
        assert_eq!(ShellKind::of("/bin/bash\n"), None);
        assert_eq!(ShellKind::of("/bin/bash\nGNU bash, version x\n"), None);
    }

    #[test]
    fn an_unknown_shell_is_left_alone() {
        for said in [
            "",
            "\n",
            "/bin/ash\n",
            "/usr/sbin/nologin\n",
            "$SHELL\n",
            "/bin/sh\nGNU bash, version 5.2.1(1)",
        ] {
            assert_eq!(ShellKind::of(said), None, "{said:?}");
        }
        assert_eq!(ShellKind::of("/usr/bin/zsh\r\n"), Some(ShellKind::Zsh));
        assert_eq!(
            ShellKind::of("/usr/bin/fish\nnot found"),
            Some(ShellKind::Fish)
        );
    }
}
