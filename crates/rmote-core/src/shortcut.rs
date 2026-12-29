//! Shortcuts on the desktop. There is nothing in them but the number of a server: whoever finds one
//! learns no address and no name of a user.

use std::{
    fs::File,
    io::{self, Write as _},
    path::{Path, PathBuf},
};

use windows::Storage::UserDataPaths;

use crate::safe_name;

/// What the program hears when a shortcut starts it. The number follows.
pub const OPEN: &str = "--open";

/// Where Windows has it. It may be in a cloud.
pub fn desktop() -> Option<PathBuf> {
    let path = UserDataPaths::GetDefault().and_then(|paths| paths.Desktop());
    let path = path.ok()?.to_string_lossy();
    (!path.is_empty()).then(|| PathBuf::from(path))
}

/// Puts one into `folder`, beside those that are there. `program` is RMote itself.
pub fn shortcut(folder: &Path, name: &str, program: &Path, id: u64) -> io::Result<PathBuf> {
    let name = safe_name(name.as_bytes());
    let bytes = link(program, &format!("{OPEN} {id}"))?;
    for count in 1..100 {
        let name = match count {
            1 => format!("{name}.lnk"),
            count => format!("{name} ({count}).lnk"),
        };
        let path = folder.join(name);
        match File::create_new(&path) {
            Ok(mut file) => {
                file.write_all(&bytes)?;
                return Ok(path);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::other("there are too many of them"))
}

/// So many letters Windows has room for, with a zero at the end.
const ROOM: usize = 260;

/// The way to a file through the folders, as Explorer has it. Without it a shortcut works, but its
/// properties do not say what it starts. `None` for a path that does not begin with a disk.
fn way(path: &str) -> Option<Vec<u8>> {
    let mut parts = path.split('\\').peekable();
    let disk = parts.next().filter(|disk| disk.len() == 2)?;
    // "This PC", which is 20D04FE0-3AEA-1069-A2D8-08002B30309D.
    let computer = [
        0x1f, 0x50, 0xe0, 0x4f, 0xd0, 0x20, 0xea, 0x3a, 0x69, 0x10, 0xa2, 0xd8, 8, 0, 0x2b, 0x30,
        0x30, 0x9d,
    ];
    let mut items = vec![computer.to_vec()];
    items.push([b"/", disk.as_bytes(), b"\\", &[0; 19]].concat());
    while let Some(name) = parts.next() {
        // What it is, no size and no time, and its attributes.
        let (kind, attributes) = match parts.peek() {
            Some(_) => (0x35, 0x10),
            None => (0x36, 0x20),
        };
        let mut item = vec![kind, 0, 0, 0, 0, 0, 0, 0, 0, 0, attributes, 0];
        item.extend(name.encode_utf16().flat_map(u16::to_le_bytes));
        item.extend([0; 4]);
        items.push(item);
    }
    let mut way = Vec::new();
    for item in items {
        way.extend(u16::try_from(item.len() + 2).ok()?.to_le_bytes());
        way.extend(item);
    }
    way.extend([0; 2]);
    Some(way)
}

/// As in [MS-SHLLINK]: a head, where the program is, a few texts, and the path once more in the
/// way in which every letter survives.
fn link(program: &Path, arguments: &str) -> io::Result<Vec<u8>> {
    const HAS_WAY: u32 = 0x1;
    const HAS_PLACE: u32 = 0x2;
    const HAS_FOLDER: u32 = 0x10;
    const HAS_ARGUMENTS: u32 = 0x20;
    const HAS_ICON: u32 = 0x40;
    const IS_UNICODE: u32 = 0x80;
    const HAS_PATH_BLOCK: u32 = 0x200;

    let path = program.to_string_lossy();
    let wide: Vec<u16> = path.encode_utf16().collect();
    // Letters that old programs would not know.
    let plain: Vec<u8> = path
        .chars()
        .map(|letter| {
            u8::try_from(letter)
                .ok()
                .filter(u8::is_ascii)
                .unwrap_or(b'?')
        })
        .collect();
    if wide.len() >= ROOM || plain.len() >= ROOM {
        return Err(io::Error::other(
            "the path of RMote is too long for a shortcut",
        ));
    }

    let mut link = Vec::new();
    let long = |link: &mut Vec<u8>, number: u32| link.extend(number.to_le_bytes());
    long(&mut link, 0x4c);
    // 00021401-0000-0000-C000-000000000046
    link.extend([1, 0x14, 2, 0, 0, 0, 0, 0, 0xc0, 0, 0, 0, 0, 0, 0, 0x46]);
    let way = way(&path).and_then(|way| Some((u16::try_from(way.len()).ok()?, way)));
    let mut flags = HAS_PLACE | HAS_FOLDER | HAS_ARGUMENTS | HAS_ICON | IS_UNICODE | HAS_PATH_BLOCK;
    if way.is_some() {
        flags |= HAS_WAY;
    }
    long(&mut link, flags);
    // An ordinary file, of no time and size.
    long(&mut link, 0x20);
    link.extend([0; 28]);
    // The first icon, and a window as usual.
    long(&mut link, 0);
    long(&mut link, 1);
    link.extend([0; 12]);
    if let Some((size, way)) = way {
        link.extend(size.to_le_bytes());
        link.extend(way);
    }

    let text = |letters: &[u16]| -> Vec<u8> {
        letters
            .iter()
            .flat_map(|letter| letter.to_le_bytes())
            .collect()
    };
    let size = |count: usize| u32::try_from(count).unwrap_or(u32::MAX);

    // Where it is: on a fixed disk without a name.
    const HEAD: usize = 0x24;
    const DISK: usize = 0x11;
    let path_at = HEAD + DISK;
    let rest_at = path_at + plain.len() + 1;
    let wide_at = rest_at + 1;
    let wide_rest_at = wide_at + wide.len() * 2 + 2;
    let parts = [
        wide_rest_at + 2,
        HEAD,
        1,
        HEAD,
        path_at,
        0,
        rest_at,
        wide_at,
        wide_rest_at,
    ];
    for part in parts {
        long(&mut link, size(part));
    }
    for part in [DISK, 3, 0, 0x10] {
        long(&mut link, size(part));
    }
    link.push(0);
    link.extend(&plain);
    link.extend([0, 0]);
    link.extend(text(&wide));
    link.extend([0; 4]);

    // Its folder, what it hears, and its icon.
    let folder = program.parent().unwrap_or(program).to_string_lossy();
    for part in [&*folder, arguments, &*path] {
        let letters: Vec<u16> = part.encode_utf16().collect();
        link.extend(
            u16::try_from(letters.len())
                .unwrap_or(u16::MAX)
                .to_le_bytes(),
        );
        link.extend(text(&letters));
    }

    // The path once more.
    long(&mut link, 0x314);
    long(&mut link, 0xa000_0001);
    let mut plain = plain;
    plain.resize(ROOM, 0);
    link.extend(plain);
    let mut wide = wide;
    wide.resize(ROOM, 0);
    link.extend(text(&wide));
    // Nothing more.
    long(&mut link, 0);
    Ok(link)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]
mod tests {
    use super::*;

    #[test]
    fn a_shortcut_has_only_a_number_and_never_replaces_another() {
        let folder = tempfile::tempdir().unwrap();
        let program = Path::new(r"C:\Программы\RMote\rmote.exe");
        let one = shortcut(folder.path(), r"..\web:01", program, 7).unwrap();
        assert_eq!(one, folder.path().join(".._web_01.lnk"));
        let before = std::fs::read(&one).unwrap();
        let other = shortcut(folder.path(), r"..\web:01", program, 8).unwrap();
        assert_eq!(other, folder.path().join(".._web_01 (2).lnk"));
        assert_eq!(std::fs::read(&one).unwrap(), before);
        let wide =
            |text: &str| -> Vec<u8> { text.encode_utf16().flat_map(u16::to_le_bytes).collect() };
        let has = |text: &str| {
            let text = wide(text);
            before.windows(text.len()).any(|part| part == text)
        };
        assert!(has("--open 7") && has(r"C:\Программы\RMote\rmote.exe"));
        assert!(!has("web"));
    }

    #[test]
    fn windows_knows_the_desktop() {
        assert!(desktop().unwrap().is_absolute());
    }
}
