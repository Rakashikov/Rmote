//! The boundaries between the crates, checked instead of remembered.
#![allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]

use std::path::{Path, PathBuf};

fn crates() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_owned()
}

fn sources(dir: &Path) -> Vec<(String, String)> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files.extend(sources(&path));
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            files.push((name, std::fs::read_to_string(&path).unwrap()));
        }
    }
    files
}

/// Files under `dir`, except `allowed`, that contain one of `words`.
fn offenders(dir: &str, allowed: &[&str], words: &[&str]) -> Vec<String> {
    let mut found = Vec::new();
    for (name, text) in sources(&crates().join(dir)) {
        for word in words {
            if !allowed.contains(&name.as_str()) && text.contains(word) {
                found.push(format!("{dir}/{name} uses {word}"));
            }
        }
    }
    found
}

fn dependencies(name: &str) -> String {
    let manifest = std::fs::read_to_string(crates().join(name).join("Cargo.toml")).unwrap();
    let start = manifest.find("[dependencies]").unwrap_or(manifest.len());
    let end = manifest[start..]
        .find("[dev-dependencies]")
        .map_or(manifest.len(), |ix| start + ix);
    manifest[start..end].to_owned()
}

#[test]
fn the_engines_do_not_know_the_interface() {
    assert!(!dependencies("rmote-core").contains("gpui"));
    assert!(!dependencies("rmote-terminal").contains("gpui"));
}

#[test]
fn the_engines_do_not_know_each_other() {
    assert!(!dependencies("rmote-core").contains("rmote-"));
    assert!(!dependencies("rmote-terminal").contains("rmote-"));
}

#[test]
fn raw_colours_and_pixels_live_in_the_theme() {
    assert_eq!(
        offenders(
            "rmote/src",
            &["theme.rs"],
            &["px(", "rgb(", "rgba(", "hsla("]
        ),
        [""; 0]
    );
}

#[test]
fn only_the_engine_talks_to_servers() {
    for part in ["rmote", "rmote-terminal"] {
        let known = dependencies(part);
        assert!(
            ["russh", "tokio", "rustls"]
                .iter()
                .all(|one| !known.contains(one)),
            "{part}"
        );
    }
    // Who is trusted is decided and written down in one place.
    assert_eq!(offenders("rmote/src", &[], &["known_hosts"]), [""; 0]);
}

#[test]
fn programs_are_started_in_one_place() {
    for source in ["rmote/src", "rmote-terminal/src", "rmote-core/src"] {
        assert_eq!(
            offenders(source, &["shell.rs"], &["portable_pty", "process::Command"]),
            [""; 0]
        );
    }
}
