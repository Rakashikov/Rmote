# Servers and secrets, checked by hand

What tests cannot see: the real Credential Manager, a real start of the program, and the look of the window. Repeat it
after changes to `vault.rs`, `secrets.rs`, `store.rs`, `place.rs` or `host_dialog.rs`.

28 December 2026, Windows 11. The server was the `sshd` of Git for Windows on `127.0.0.1` with keys made for the
occasion. RMote was driven as with `just look`, with a home folder and an `%APPDATA%` of its own. The Credential Manager
was the real one: remove the entries that begin with `RMote/` afterwards (`cmdkey /list`, from PowerShell: Git Bash
takes `/list` for a path).

| Checked | Result |
|---|---|
| Add a server with a new folder and a key file, save and connect | works |
| Sign in with a passphrase and Remember | the entry is in the Credential Manager, for this computer only |
| Close RMote and start it again | the same tab, "Not connected yet", nothing goes out by itself |
| Connect after that | no question at all |
| The passphrase in `hosts.json`, `session.json` and the log | not there |
| Delete a server that has a remembered password | the entry vanishes from the Credential Manager |
| Search in a terminal with Ctrl+Shift+K, recent servers on the start page | works |
| 500 servers in 12 folders | the list scrolls |

## Speed

Debug build, from the start of the program until it has drawn a frame and ended, the median of nine runs in turn.

| Servers in the list | Time |
|---|---|
| none | 507 ms |
| 500 | 523 ms |

Wanted: at most 50 ms more.

## Not checked by hand

- A remembered password on a real server. Tests cover it with the test server; the entry for the deletion above was
  made with `cmdkey`.
- Two windows of RMote at once, and a window on a screen that is gone. Tests cover both.
- The window for choosing a key file.
