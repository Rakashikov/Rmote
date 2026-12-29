# Connections and passwords, checked by hand

What tests cannot see: the real Credential Manager, a real server in between, WSL, and the look of the windows. Repeat it
after changes to `vault.rs`, `lock.rs`, `route.rs`, `shortcut.rs`, `session_dialog/` or `passwords_window/`.

29 December 2026, Windows 11. There were two servers on `127.0.0.1`: the `sshd` of Git for Windows with a key that has a
passphrase, and the server of the tests with a password. RMote was driven as with `just look`, with a home folder and an
`%APPDATA%` of its own. The Credential Manager was the real one: remove the entries that begin with `RMote/` afterwards
(`cmdkey /list`, from PowerShell).

| Checked | Result |
|---|---|
| Connect to an address without a name | the key of the server first, then the name, then the password |
| After signing in | a strip offers to save the password, and the terminal has the keys |
| Save, start again, connect | only the name is asked, with the known one filled in |
| Set a master password, move everything into the encrypted file | the entry leaves Windows, the file has only what is encrypted |
| Start again and sign in | no master password |
| Show the passwords | the master password is asked every time |
| The same file without the key in Windows, as on another computer | the master password is asked once |
| A server behind another one | works, each asks for its own key and password |
| WSL with a folder and a command with quotes and two spaces | arrives as it was typed |
| An SFTP tab: both sides, the arrows, a name that is taken | works |
| Passwords and passphrases in the files and the output of RMote | not there |
| A shortcut, read and started by Windows, in a folder with spaces and Russian letters | the program hears `--open` and the number |

## Not checked by hand

- The question of Windows Hello before passwords are shown.
- A shortcut on the real desktop: the one above was in another folder.
- A server on another computer, a real proxy.
- Files dragged with a real mouse. Tests send the same events as Windows.
