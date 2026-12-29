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

/// Windows only shows these. It may run anything else: every language that is installed here can
/// put its own files among the programs, and nobody expects that of a file that is looked at.
const SHOWN: [&str; 44] = [
    "txt", "log", "pdf", "rtf", "csv", "tsv", "epub", "djvu", "docx", "xlsx", "pptx", "odt", "ods",
    "odp", "png", "jpg", "jpeg", "gif", "bmp", "webp", "ico", "tif", "tiff", "heic", "avif", "mp3",
    "wav", "ogg", "flac", "m4a", "mp4", "mkv", "avi", "mov", "webm", "zip", "7z", "rar", "gz",
    "tgz", "tar", "bz2", "xz", "zst",
];

/// Whether it is opened as text instead.
pub fn runs(file: &Path) -> bool {
    let ending = file
        .extension()
        .map(|it| it.to_string_lossy().to_lowercase());
    !ending.is_some_and(|ending| SHOWN.contains(&ending.as_str()))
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
        // Whatever a language has put into Windows for its files.
        for name in [
            "setup.EXE",
            "run.ps1",
            "a.txt.js",
            "deploy.sh",
            "x.py",
            "a.new",
            "exe",
        ] {
            assert!(runs(Path::new(name)), "{name}");
        }
        for name in ["photo.JPG", "book.pdf", "notes.txt"] {
            assert!(!runs(Path::new(name)), "{name}");
        }
    }
}
