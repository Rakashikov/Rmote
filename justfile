set windows-shell := ["powershell.exe", "-NoLogo", "-NoProfile", "-Command"]

# List the commands
default:
    @just --list

# Everything that must pass before a task is done
check: fmt-check lint test deny

fmt-check:
    cargo fmt --all --check

lint:
    # Without the tests, too: they switch on functions of the library that the program does not have.
    cargo clippy --workspace -- -D warnings
    cargo clippy --workspace --all-targets -- -D warnings

# Run the tests, optionally only those matching a filter
test *filter:
    cargo nextest run --workspace {{filter}}

# Licences, known vulnerabilities, duplicate and unknown sources
deny:
    cargo deny check

# Start the app
run:
    cargo run -p rmote

# Release speed with symbols, for a profiler
profile:
    cargo run -p rmote --profile profiling

# Start the app, save shots/window.png, stop it
shot:
    cargo build -p rmote
    powershell.exe -NoProfile -ExecutionPolicy Bypass -File tools/shot.ps1

# Click through the real window: commands on stdin, one per line (click, key, wait, screenshot x.png)
look:
    cargo build -p rmote --features driver --target-dir target/driver
    $env:GPUI_KIT_DRIVER='stdin'; $env:GPUI_KIT_DRIVER_SIZE='1280x800'; target/driver/debug/rmote.exe

# Format and apply clippy suggestions
fix:
    cargo clippy --workspace --all-targets --fix --allow-dirty --allow-staged
    cargo fmt --all

# How fast output becomes a screen
measure:
    cargo run -p rmote-terminal --release --example measure

# How fast output comes from a server, without a network between
measure-ssh:
    cargo test -p rmote-core --release --test session measure -- --ignored --nocapture

# How fast files go to a server and come back, without a network between
measure-files:
    cargo test -p rmote-core --release --test files measure -- --ignored --nocapture
