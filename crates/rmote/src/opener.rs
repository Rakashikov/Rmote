//! Opens a file of this computer in another program.

use std::{io, path::Path, rc::Rc};

use gpui_kit::{App, Global};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    /// In the program that Windows has for it.
    View,
    /// As text.
    Edit,
    /// Windows asks for the program.
    Choose,
}

type Open = dyn Fn(How, &Path, &mut App) -> io::Result<()>;

/// Tests put their own here.
pub struct Opener(pub Rc<Open>);

impl Global for Opener {}

/// Windows would run these, and nobody expects that of a file that is only looked at.
const RUNS: [&str; 30] = [
    "exe",
    "com",
    "bat",
    "cmd",
    "ps1",
    "psm1",
    "vbs",
    "vbe",
    "js",
    "jse",
    "wsf",
    "wsh",
    "msi",
    "msp",
    "mst",
    "scr",
    "hta",
    "cpl",
    "reg",
    "lnk",
    "pif",
    "jar",
    "inf",
    "msc",
    "application",
    "gadget",
    "chm",
    "url",
    "scf",
    "ws",
];

pub fn runs(file: &Path) -> bool {
    let ending = file
        .extension()
        .map(|it| it.to_string_lossy().to_lowercase());
    ending.is_some_and(|ending| RUNS.contains(&ending.as_str()))
}

pub fn open(how: How, file: &Path, cx: &mut App) -> io::Result<()> {
    let how = if how == How::View && runs(file) {
        How::Edit
    } else {
        how
    };
    if let Some(opener) = cx.try_global::<Opener>() {
        let open = opener.0.clone();
        return open(how, file, cx);
    }
    match how {
        How::View => cx.open_with_system(file),
        How::Edit => rmote_core::edit(file)?,
        How::Choose => rmote_core::choose_program(file)?,
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_is_not_run() {
        for name in ["setup.EXE", "run.ps1", "a.txt.js"] {
            assert!(runs(Path::new(name)), "{name}");
        }
        for name in ["photo.jpg", "nginx.conf", "exe", "deploy.sh"] {
            assert!(!runs(Path::new(name)), "{name}");
        }
    }
}
