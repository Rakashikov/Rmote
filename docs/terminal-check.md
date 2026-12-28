# The terminal, checked by hand

What tests cannot see: speed, and real programs in the real window. Repeat it after changes to `rmote-terminal`,
`terminal.rs` or `terminal_view.rs`.

## Speed

Release build, 28 December 2026, Windows 11, one computer.

| What | Wanted | Measured |
|---|---|---|
| Output becomes a screen (`just measure`) | at least 50 MB/s | 109 MB/s |
| Picture of a 200 × 60 screen | at most 2 ms | 0.3 ms, 0.6 ms at worst 1% |
| Drawing the terminal while Linux prints 100 MB, 95% of frames | below 16 ms | 3.5 ms |
| Ctrl+C stops that output | within 0.5 s | about 0.04 s |
| Looking through the whole past for a text that is not there | – | 18 ms |

## Programs

In WSL with Ubuntu 24.04, driven by `just look`.

| Program | Checked | Result |
|---|---|---|
| vim | Russian and Latin text, a click moves the cursor, a new size of the window, the shell is back afterwards | works |
| tmux | split, scrolling and choosing a pane with the mouse, frames without gaps | works |
| less | pages, wheel | works |
| top | reverse header, bold numbers | works |
| `sleep` | Ctrl+C with the Russian letter on the key | works |

## Not checked by hand

- htop is not installed there. Its recorded output is a test of `rmote-terminal`.
- Pasting from other programs of Windows. Tests cover it with the clipboard of the test window.
- Input methods, such as Chinese.
