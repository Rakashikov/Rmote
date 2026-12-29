# Files, checked by hand

What tests cannot see: a real `sftp-server`, the look of the panel, and the speed. Repeat it after changes to
`files.rs`, `transfer.rs`, `transfers.rs`, `file_panel.rs` or `transfer_list.rs`.

29 December 2026, Windows 11. The server was the `sshd` of Git for Windows with its `sftp-server` on `127.0.0.1`, with
keys and folders made for the occasion. RMote was driven as with `just look`, with a home folder and an `%APPDATA%` of
its own.

| Checked | Result |
|---|---|
| The panel after signing in, sizes, dates, Russian names | works |
| Download a file of 150 MB and a folder at once | works, the same bytes arrive |
| Download both again | asks about each name, one answer can be for the rest |
| Delete a folder | says how many files are in it, Enter does not delete |
| The menu, a double click into a folder | works |
| The connection is cut in the middle of 1.5 GB | the half file vanishes, the download begins again by itself, the same bytes arrive |
| The terminal prints 300 000 lines during a download | both go on |
| Upload and download a folder with Russian names and 200 MB, replace, rename, delete | works, without the window: `a_real_server` in `tests/files.rs` |

## Speed

Release build, 512 MB, `just measure-files`, the slowest of three rounds.

| What | Wanted | Measured |
|---|---|---|
| Upload to the test server | at least 50 MB/s | 374 MB/s |
| Download from it | at least 50 MB/s | 326 MB/s |

There is no network between the two, so this is the limit of RMote and not of a real server.

## Not checked by hand

- Files dragged from the real Explorer: the driver cannot do it. Tests send the same events as Windows.
- The windows of Windows for choosing files and folders.
- Rights of a replaced file on a real Linux server: the `sshd` of Windows makes them up. Tests cover it.
- A server on another computer and a slow network.
