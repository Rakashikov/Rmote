//! Files with the rights of root, through `sudo`.

use std::sync::atomic::{AtomicU64, Ordering};

use rmote_core::{Raised, Secret, Unraised};

use super::{
    server::{Rules, Sudo, sftp::Tree},
    *,
};

const RIGHT: Sudo = Sudo {
    password: Some("master"),
    only_su: false,
    says: None,
    no_files: false,
};

fn with(tree: &Tree, sudo: Option<Sudo>) -> Guest {
    Guest::of(Rules {
        files: Some(tree.clone()),
        sudo,
        ..Rules::default()
    })
}

fn password(text: &str) -> Raised {
    Raised::new(Some(Secret::from(text.to_owned())))
}

fn raise(guest: &Guest, raised: &Raised) -> Result<Files, Unraised> {
    block_on(guest.session.raise(raised))
}

fn path(text: &str) -> RemotePath {
    RemotePath::new(text)
}

/// `/etc/app` belongs to root and `/home/me` to number 1000.
fn tree() -> Tree {
    let tree = Tree::default();
    tree.file("/etc/app/secret.conf", "old");
    tree.set_owner("/etc/app", 0, 0);
    tree.set_owner("/etc/app/secret.conf", 0, 7);
    tree.set_mode("/etc/app/secret.conf", 0o640);
    tree.set_owner("/home/me", 1000, 1000);
    tree.lock_away("/etc/app");
    tree
}

#[test]
fn root_sees_what_others_do_not() {
    let tree = tree();
    let guest = with(&tree, Some(RIGHT));
    let folder = path("/etc/app");
    let plain = guest.files();
    assert_eq!(block_on(plain.list(&folder)), Err(FileError::Denied));
    assert!(plain.raised().is_none());
    let files = raise(&guest, &password("master")).unwrap();
    assert_eq!(block_on(files.list(&folder)).unwrap().len(), 1);
    assert!(files.raised().is_some());
    assert_eq!(guest.server.connections(), 1);
}

#[test]
fn the_password_is_in_no_command() {
    let guest = with(&tree(), Some(RIGHT));
    let raised = password("master");
    let files = raise(&guest, &raised).unwrap();
    block_on(files.copy(vec![path("/etc/app")], &path("/home/me"))).unwrap();
    let commands = guest.server.commands();
    assert!(!commands.is_empty());
    assert!(
        !commands.iter().any(|it| it.contains("master")),
        "{commands:?}"
    );
    assert!(!format!("{raised:?}").contains("master"));
}

#[test]
fn nobody_is_asked_where_sudo_asks_nobody() {
    let sudo = Sudo {
        password: None,
        ..RIGHT
    };
    let guest = with(&tree(), Some(sudo));
    let files = raise(&guest, &Raised::new(None)).unwrap();
    // Had the password been sent, it would be taken for a word of the files.
    assert!(block_on(files.list(&path("/etc/app"))).is_ok());
    let files = raise(&guest, &password("unneeded")).unwrap();
    assert!(block_on(files.list(&path("/etc/app"))).is_ok());
}

#[test]
fn it_says_when_a_password_is_needed() {
    let guest = with(&tree(), Some(RIGHT));
    let refused = raise(&guest, &Raised::new(None)).err();
    assert_eq!(refused, Some(Unraised::NeedsPassword));
    assert_eq!(guest.server.sudo_tries(), 0);
}

#[test]
fn a_wrong_password_is_sent_only_once() {
    let guest = with(&tree(), Some(RIGHT));
    let raised = password("wrong");
    assert_eq!(raise(&guest, &raised).err(), Some(Unraised::WrongPassword));
    assert_eq!(raise(&guest, &raised).err(), Some(Unraised::WrongPassword));
    assert_eq!(guest.server.sudo_tries(), 1);
}

#[test]
fn su_does_where_nothing_else_is_allowed() {
    let sudo = Sudo {
        only_su: true,
        ..RIGHT
    };
    let guest = with(&tree(), Some(sudo));
    let files = raise(&guest, &password("master")).unwrap();
    assert!(block_on(files.list(&path("/etc/app"))).is_ok());
    let tries = guest.server.sudo_tries();
    block_on(files.copy(vec![path("/etc/app")], &path("/home/me"))).unwrap();
    // It knows the way by now.
    assert_eq!(guest.server.sudo_tries(), tries + 1);
}

#[test]
fn it_says_why_there_is_no_root() {
    let says = [
        ("me is not in the sudoers file.\n", Unraised::NotAllowed),
        (
            "Sorry, user me may not run sudo on here.\n",
            Unraised::NotAllowed,
        ),
        (
            "sudo: sorry, you must have a tty to run sudo\n",
            Unraised::NeedsTerminal,
        ),
        (
            "Something odd.\n",
            Unraised::Files(FileError::Refused("Something odd".to_owned())),
        ),
    ];
    for (says, wanted) in says {
        let sudo = Sudo {
            says: Some(says),
            ..RIGHT
        };
        let guest = with(&tree(), Some(sudo));
        assert_eq!(raise(&guest, &password("master")).err(), Some(wanted));
    }
    let guest = with(&tree(), None);
    assert_eq!(
        raise(&guest, &password("master")).err(),
        Some(Unraised::NoSudo)
    );
    let sudo = Sudo {
        no_files: true,
        ..RIGHT
    };
    let guest = with(&tree(), Some(sudo));
    assert_eq!(
        raise(&guest, &password("master")).err(),
        Some(Unraised::NoFiles)
    );
}

#[test]
fn without_a_connection_nobody_is_root() {
    let guest = with(&tree(), Some(RIGHT));
    guest.session.close();
    let lost = raise(&guest, &password("master")).err();
    assert_eq!(lost, Some(Unraised::Files(FileError::Lost)));
}

fn send(files: &Files, name: &str, to: &str, clash: Clash) -> Outcome {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let here = tempfile::tempdir().unwrap();
    let number = NEXT.fetch_add(1, Ordering::SeqCst);
    let from = here.path().join(format!("{number}{name}"));
    fs::write(&from, "new").unwrap();
    let told = Arc::new(Progress::default());
    block_on(upload(files, &from, &path(to), clash, &told)).unwrap()
}

#[test]
fn a_file_keeps_its_owner_when_root_replaces_it() {
    let tree = tree();
    let guest = with(&tree, Some(RIGHT));
    let files = raise(&guest, &password("master")).unwrap();
    let to = "/etc/app/secret.conf";
    assert_eq!(send(&files, "a", to, Clash::Replace), Outcome::Done);
    assert_eq!(tree.read(to).unwrap(), b"new");
    assert_eq!(tree.owner(to), Some((0, 7)));
    assert_eq!(tree.mode(to), 0o640);
}

#[test]
fn what_root_makes_belongs_to_whom_the_folder_belongs() {
    let tree = tree();
    let guest = with(&tree, Some(RIGHT));
    let files = raise(&guest, &password("master")).unwrap();
    send(&files, "a", "/home/me/new.txt", Clash::Ask);
    block_on(files.make_file(&path("/home/me/empty.txt"))).unwrap();
    block_on(files.make_folder(&path("/home/me/folder"))).unwrap();
    block_on(files.pack(&path("/home/me"), vec![b"new.txt".to_vec()])).unwrap();
    for made in ["new.txt", "empty.txt", "folder", "new.txt.tar.gz"] {
        let owner = tree.owner(format!("/home/me/{made}"));
        assert_eq!(owner, Some((1000, 1000)), "{made}");
    }
}

#[test]
fn others_change_no_owner() {
    let tree = tree();
    let guest = with(&tree, Some(RIGHT));
    let files = guest.files();
    send(&files, "a", "/home/me/new.txt", Clash::Ask);
    assert_eq!(tree.owner("/home/me/new.txt"), None);
}

#[test]
fn the_queue_goes_as_root_also_after_a_loss() {
    let tree = tree();
    let guest = with(&tree, Some(RIGHT));
    let files = raise(&guest, &password("master")).unwrap();
    let here = tempfile::tempdir().unwrap();
    let queue = guest.session.transfers();
    let from = vec![path("/etc/app/secret.conf")];
    queue.download(from.clone(), here.path(), files.raised());
    until("the file", || here.path().join("secret.conf").exists());
    // The same without root, at the same time.
    let other = tempfile::tempdir().unwrap();
    queue.download(from.clone(), other.path(), None);
    let is_refused = || {
        let all = queue.changes().try_recv().unwrap_or_default();
        all.iter().any(|it| matches!(it.state, State::Failed(_)))
    };
    until("a refusal", is_refused);
    drop(files.clone());
    guest.server.hang_up();
    guest.signs_in_again();
    guest.works();
    let third = tempfile::tempdir().unwrap();
    queue.download(from, third.path(), files.raised());
    until("the file again", || {
        third.path().join("secret.conf").exists()
    });
}
