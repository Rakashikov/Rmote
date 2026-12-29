//! What a file is, told by its name. A picture says it faster than the ending.

use gpui_kit::{App, Hsla, assets::IconName, component::ActiveTheme as _};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileKind {
    Folder,
    Picture,
    Archive,
    Code,
    Text,
    Film,
    Sound,
    Key,
    Other,
}

impl FileKind {
    /// Of a file, not of a folder.
    pub fn of(name: &str) -> Self {
        let name = name.to_lowercase();
        if name.starts_with("id_") || name.contains("authorized_keys") {
            return Self::Key;
        }
        let Some((_, ending)) = name.rsplit_once('.') else {
            return Self::Other;
        };
        match ending {
            "png" | "jpg" | "jpeg" | "gif" | "svg" | "webp" | "ico" | "bmp" | "heic" => {
                Self::Picture
            }
            "zip" | "gz" | "tgz" | "xz" | "bz2" | "zst" | "7z" | "rar" | "tar" | "deb" | "rpm"
            | "jar" | "iso" => Self::Archive,
            "rs" | "js" | "ts" | "vue" | "php" | "py" | "sh" | "go" | "c" | "h" | "cpp" | "cs"
            | "java" | "rb" | "html" | "css" | "sql" | "json" | "yml" | "yaml" | "toml" | "xml"
            | "ps1" | "bat" => Self::Code,
            "txt" | "md" | "log" | "conf" | "cfg" | "ini" | "env" | "csv" | "pdf" | "doc"
            | "docx" | "service" => Self::Text,
            "mp4" | "mkv" | "avi" | "mov" | "webm" => Self::Film,
            "mp3" | "wav" | "flac" | "ogg" | "m4a" => Self::Sound,
            "pem" | "key" | "crt" | "cer" | "pub" | "ppk" | "p12" | "pfx" => Self::Key,
            _ => Self::Other,
        }
    }

    pub fn icon(self) -> IconName {
        match self {
            Self::Folder => IconName::Folder,
            Self::Picture => IconName::FileImage,
            Self::Archive => IconName::FileArchive,
            Self::Code => IconName::FileCode,
            Self::Text => IconName::FileText,
            Self::Film => IconName::FilePlay,
            Self::Sound => IconName::FileMusic,
            Self::Key => IconName::FileKey,
            Self::Other => IconName::File,
        }
    }

    pub fn color(self, cx: &App) -> Hsla {
        let colors = cx.theme();
        match self {
            Self::Folder => colors.link,
            Self::Picture | Self::Film | Self::Sound => colors.magenta,
            Self::Archive => colors.warning,
            Self::Code => colors.cyan,
            Self::Key => colors.success,
            Self::Text | Self::Other => colors.muted_foreground,
        }
    }
}

/// In a word, for a column.
pub fn kind_name(name: &str) -> String {
    let word = match FileKind::of(name) {
        FileKind::Folder => "Folder",
        FileKind::Picture => "Picture",
        FileKind::Archive => "Archive",
        FileKind::Code => "Code",
        FileKind::Text => "Text",
        FileKind::Film => "Video",
        FileKind::Sound => "Sound",
        FileKind::Key => "Key",
        FileKind::Other => {
            let ending = name.rsplit_once('.').filter(|(name, _)| !name.is_empty());
            let ending = ending.map(|(_, ending)| ending.to_uppercase());
            let short = ending.filter(|it| (1..=5).contains(&it.chars().count()));
            return short.map_or_else(|| "File".to_owned(), |ending| format!("{ending} file"));
        }
    };
    word.to_owned()
}

/// As `ls` writes them, without the kind.
pub fn rights(mode: u32) -> String {
    let special = [(0o4000, 's'), (0o2000, 's'), (0o1000, 't')];
    let groups = special.into_iter().zip([6, 3, 0]);
    let letters = groups.flat_map(|((bit, letter), shift)| {
        let may = |right: u32| mode >> shift & right != 0;
        let run = match (mode & bit != 0, may(1)) {
            (true, true) => letter,
            (true, false) => letter.to_ascii_uppercase(),
            (false, true) => 'x',
            (false, false) => '-',
        };
        let or = |is_so, letter| if is_so { letter } else { '-' };
        [or(may(4), 'r'), or(may(2), 'w'), run]
    });
    letters.collect()
}

/// What one of the three groups may do, in words. Only the last three bits count.
pub fn may(bits: u32, is_folder: bool) -> String {
    let words = if is_folder {
        ["look", "change", "go in"]
    } else {
        ["read", "change", "run"]
    };
    let can = [4, 2, 1].into_iter().zip(words);
    let can: Vec<_> = can
        .filter(|(bit, _)| bits & bit != 0)
        .map(|(_, word)| word)
        .collect();
    if can.is_empty() {
        "nothing".to_owned()
    } else {
        can.join(", ")
    }
}

/// What stands below a list: `2 folders, 14 files, 3.4 MB`.
pub fn sum(items: impl IntoIterator<Item = (bool, u64)>) -> String {
    let (mut folders, mut files, mut size) = (0_usize, 0_usize, 0_u64);
    for (is_folder, bytes) in items {
        if is_folder {
            folders += 1;
        } else {
            files += 1;
            size = size.saturating_add(bytes);
        }
    }
    let count = |count: usize, one: &str| match count {
        0 => None,
        1 => Some(format!("1 {one}")),
        count => Some(format!("{count} {one}s")),
    };
    let size = (files > 0).then(|| crate::file_panel::bytes(size));
    let parts = [count(folders, "folder"), count(files, "file"), size];
    parts.into_iter().flatten().collect::<Vec<_>>().join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_tells_the_kind() {
        let names = [
            "Logo.PNG",
            "dump.sql.gz",
            "main.rs",
            "notes.txt",
            "a.mp4",
            "a.mp3",
            "id_ed25519",
            "server.pem",
            "Makefile",
            ".bashrc",
        ];
        let wanted = [
            FileKind::Picture,
            FileKind::Archive,
            FileKind::Code,
            FileKind::Text,
            FileKind::Film,
            FileKind::Sound,
            FileKind::Key,
            FileKind::Key,
            FileKind::Other,
            FileKind::Other,
        ];
        assert_eq!(names.map(FileKind::of), wanted);
    }

    #[test]
    fn rights_are_written_like_ls() {
        let modes = [0o644, 0o755, 0o4711, 0o4600, 0o1777, 0];
        let wanted = [
            "rw-r--r--",
            "rwxr-xr-x",
            "rws--x--x",
            "rwS------",
            "rwxrwxrwt",
            "---------",
        ];
        assert_eq!(modes.map(rights), wanted);
    }

    #[test]
    fn rights_are_said_in_words() {
        assert_eq!(may(0o644 >> 6, false), "read, change");
        assert_eq!(may(0o755, true), "look, go in");
        assert_eq!(may(0o750, false), "nothing");
    }

    #[test]
    fn a_column_names_the_kind() {
        let names = ["a.png", "data.sqlite", "Makefile", ".bashrc", "x.verylong"];
        let wanted = ["Picture", "File", "File", "File", "File"];
        assert_eq!(names.map(kind_name), wanted);
        assert_eq!(kind_name("a.db"), "DB file");
    }

    #[test]
    fn the_foot_counts_and_sums() {
        let said = sum([(true, 0), (true, 0), (false, 1024), (false, 512)]);
        assert_eq!(said, "2 folders, 2 files, 1.5 KB");
        assert_eq!(sum([(false, 7)]), "1 file, 7 B");
        assert_eq!(sum([(true, 4096)]), "1 folder");
        assert_eq!(sum([]), "");
    }
}
