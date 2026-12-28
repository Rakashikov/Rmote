# SSH, checked by hand

What tests cannot see: a real server, `ssh` beside RMote, and speed. Repeat it after changes to `session.rs`,
`sign_in.rs`, `remote.rs` or `connection.rs`.

28 December 2026, Windows 11. The server was the `sshd` of Git for Windows, started without administrator rights on
`127.0.0.1` with keys made for the occasion. RMote was driven by `just look`, with a home folder of its own.

| Checked | Result |
|---|---|
| A new key is asked about, trusted, and written down | works |
| A key file with a passphrase, wrong once, then right | works |
| A key file without a passphrase | works, nothing is asked |
| Russian text, `vim`, `less`, a new size of the window | works |
| Ctrl+C with the Russian letter on the key | works |
| Duplicate Tab | a second shell without a second sign-in |
| The server is stopped, then started again | both tabs fade, count down, and get new shells below the old text |
| The server has another key while RMote connects again | asks; Enter means "Do not connect" |
| `ssh` and `ssh-keygen` read what RMote wrote in `known_hosts` | works |
| RMote reads what `ssh` wrote there | works, nothing is asked |

## Speed

Release build.

| What | Wanted | Measured |
|---|---|---|
| Output from the test server, without a screen (`just measure-ssh`) | at least 50 MB/s | 390 MB/s |
| Output becomes a screen (`just measure`) | at least 50 MB/s | 109 MB/s |
| Drawing the terminal during `cat` of 100 MB over SSH, 95% of frames | below 16 ms | 1 ms, 60 frames a second |
| The same `cat` of 100 MB on that `sshd` | – | 15 s; `ssh -tt` without any screen: 22 s |

The last line is the limit of that server: its terminals are slow. A fast real server was not measured.

## Not checked by hand

- The agent of Windows and Pageant. A test covers an agent that speaks through a pipe of Windows.
- Remembered secrets are in `servers-check.md`.
- Passwords and codes on a real server. Tests cover both with the test server.
- A server on another computer, a slow network, a network that vanishes without a word. Tests cover silence.
- Keys of the kinds RSA and ECDSA on a real server.
