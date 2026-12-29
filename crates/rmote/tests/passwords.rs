//! The window with everything that is remembered for signing in.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "a failed setup must fail the test"
)]

#[path = "../../rmote-core/tests/server/mod.rs"]
mod server;
mod window;

use std::{fs, time::Duration};

use gpui_kit::{AppContext as _, Entity, Modifiers, TestAppContext, test::TestWindowExt as _};
use rmote::passwords_window::PasswordsWindow;
use rmote_core::{Change, Confirmed, Credential, Entry, Keeping, Policy, Secret, Vault, With};
use window::{Before, Fixture, prepare};

fn secret(text: &str) -> Secret {
    text.to_owned().into()
}

fn password(text: &str) -> Entry {
    Entry::password(&text.parse().unwrap())
}

/// Three passwords and a passphrase.
fn fill(before: &Before) {
    let vault = &before.vault;
    for (place, word) in [
        ("me@web", "one"),
        ("you@db:2222", "two"),
        ("root@api", "three"),
    ] {
        vault.put(&password(place), &secret(word)).unwrap();
    }
    let key = Entry::Passphrase {
        file: "C:/keys/id".into(),
    };
    vault.put(&key, &secret("four")).unwrap();
}

struct Passwords {
    window: Fixture,
    main: Fixture,
    view: Entity<PasswordsWindow>,
    vault: Vault,
}

impl std::ops::Deref for Passwords {
    type Target = Fixture;

    fn deref(&self) -> &Fixture {
        &self.window
    }
}

impl Passwords {
    async fn open(before: &Before, cx: &mut TestAppContext) -> Self {
        prepare(cx);
        let main = before.open(cx).await;
        Self::beside(main, before, cx)
    }

    fn beside(main: Fixture, before: &Before, cx: &mut TestAppContext) -> Self {
        main.keys("ctrl-shift-p", cx);
        cx.run_until_parked();
        let there = main.view.read_with(cx, |view, _| view.passwords()).unwrap();
        let view = there
            .downcast::<gpui_kit::base::Root>()
            .unwrap()
            .update(cx, |root, _, _| root.view().clone().downcast().unwrap())
            .unwrap();
        let this = Self {
            window: main.beside(there),
            main,
            view,
            vault: before.vault.clone(),
        };
        this.settle(cx);
        this
    }

    /// Lets the keeper finish.
    fn settle(&self, cx: &mut TestAppContext) {
        cx.run_until_parked();
        self.in_window(cx, |_, _| {});
    }

    fn table(&self, cx: &mut TestAppContext) -> Vec<[String; 4]> {
        self.view.read_with(cx, |view, cx| view.table(cx))
    }

    fn column(&self, ix: usize, cx: &mut TestAppContext) -> Vec<String> {
        self.table(cx)
            .into_iter()
            .map(|row| row[ix].clone())
            .collect()
    }

    /// Types the master password where it is asked for.
    fn unlock(&self, word: &str, cx: &mut TestAppContext) {
        self.until_seen("master password", cx);
        self.types(word, cx);
        self.keys("enter", cx);
        self.let_time_pass(cx);
    }

    fn new_master(&self, word: &str, cx: &mut TestAppContext) {
        self.until_seen("new master", cx);
        self.fill("new master", word, cx);
        self.fill("master again", word, cx);
        self.click_label("Set", cx);
        self.let_time_pass(cx);
    }
}

#[gpui_kit::test]
async fn the_rules_count_at_once(cx: &mut TestAppContext) {
    let before = Before::new();
    let window = Passwords::open(&before, cx).await;
    assert_eq!(before.vault.rules().unwrap().policy, Policy::Ask);
    window.click("page Protection", cx);
    window.click("Never save", cx);
    window.settle(cx);
    window.click("saves passphrases", cx);
    window.settle(cx);
    let rules = before.vault.rules().unwrap();
    assert_eq!(
        (rules.policy, rules.saves_passphrases),
        (Policy::Never, true)
    );
    // The main window knows it, too.
    let keeper = window
        .main
        .view
        .read_with(cx, |view, _| view.keeper().clone());
    keeper.read_with(cx, |keeper, _| {
        assert_eq!(keeper.rules().policy, Policy::Never);
    });
}

#[gpui_kit::test]
async fn the_list_is_sorted_and_searched(cx: &mut TestAppContext) {
    let before = Before::new();
    fill(&before);
    let window = Passwords::open(&before, cx).await;
    assert_eq!(
        window.column(2, cx),
        ["api", "db:2222", "web", "C:/keys/id"]
    );
    assert!(window.column(3, cx).iter().all(|cell| cell == "••••••••"));
    window.click("search passwords", cx);
    window.types("DB", cx);
    assert_eq!(window.column(2, cx), ["db:2222"]);
    window.types("x", cx);
    assert!(window.sees("no passwords", cx));
}

#[gpui_kit::test]
async fn windows_is_asked_before_secrets_are_shown(cx: &mut TestAppContext) {
    let before = Before::new();
    fill(&before);
    let window = Passwords::open(&before, cx).await;
    before.vault.answer(Confirmed::No);
    window.click("show passwords", cx);
    window.settle(cx);
    assert!(window.column(3, cx).iter().all(|cell| cell == "••••••••"));
    before.vault.answer(Confirmed::Yes);
    window.click("show passwords", cx);
    window.settle(cx);
    assert_eq!(window.column(3, cx), ["three", "two", "one", "four"]);
    // They do not stay in sight.
    cx.executor().advance_clock(Duration::from_secs(61));
    window.settle(cx);
    assert!(window.column(3, cx).iter().all(|cell| cell == "••••••••"));
}

#[gpui_kit::test]
async fn a_master_password_of_another_window_counts_here(cx: &mut TestAppContext) {
    let before = Before::new();
    fill(&before);
    let window = Passwords::open(&before, cx).await;
    before.vault.answer(Confirmed::Yes);
    before.vault.set_master(Some(&secret("open"))).unwrap();
    // This one has not heard of it.
    window.click("show passwords", cx);
    window.settle(cx);
    assert!(window.column(3, cx).iter().all(|cell| cell == "••••••••"));
    window.unlock("open", cx);
    window.until("the secrets", cx, |cx| window.column(3, cx)[0] == "three");
    before.vault.set_master(None).unwrap();
    window.settle(cx);
    let window = Passwords::beside(window.main, &before, cx);
    window.click("page Protection", cx);
    before.vault.set_master(Some(&secret("other"))).unwrap();
    window.click("set master", cx);
    window.settle(cx);
    window.until_seen("master password", cx);
    assert!(!window.sees("new master", cx));
}

#[gpui_kit::test]
async fn never_is_not_for_ever(cx: &mut TestAppContext) {
    let before = Before::new();
    let window = Passwords::open(&before, cx).await;
    window.click("page Protection", cx);
    assert!(!window.sees("ask again", cx));
    before
        .vault
        .change(|rules| rules.never.push(password("me@web")))
        .unwrap();
    let window = Passwords::beside(window.main, &before, cx);
    window.click("page Protection", cx);
    window.click("ask again", cx);
    window.settle(cx);
    assert_eq!(before.vault.rules().unwrap().never, []);
    assert!(!window.sees("ask again", cx));
}

#[gpui_kit::test]
async fn a_closed_window_hides_them(cx: &mut TestAppContext) {
    let before = Before::new();
    fill(&before);
    before.vault.answer(Confirmed::Yes);
    let window = Passwords::open(&before, cx).await;
    window.click("show passwords", cx);
    window.settle(cx);
    assert_eq!(window.column(3, cx)[0], "three");
    let Passwords {
        window, main, view, ..
    } = window;
    let gone = view.downgrade();
    drop(view);
    cx.update_window(window.window, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
    assert!(gone.upgrade().is_none(), "the secrets are still there");
    let again = Passwords::beside(main, &before, cx);
    assert!(again.column(3, cx).iter().all(|cell| cell == "••••••••"));
}

#[gpui_kit::test]
async fn the_master_password_shows_them(cx: &mut TestAppContext) {
    let before = Before::new();
    fill(&before);
    let window = Passwords::open(&before, cx).await;
    // Windows has nothing to ask with, so a master password is offered.
    window.click("show passwords", cx);
    window.settle(cx);
    window.until_seen("new master", cx);
    window.fill("new master", "open", cx);
    window.click_label("Set", cx);
    assert!(window.sees("wrong master", cx));
    window.new_master("open", cx);
    window.until("the secrets", cx, |cx| window.column(3, cx)[0] == "three");
    window.click("show passwords", cx);
    // Also while everything is unlocked.
    window.click("show passwords", cx);
    window.unlock("wrong", cx);
    window.until_seen("not right", cx);
    assert_eq!(window.column(3, cx)[0], "••••••••");
    window.unlock("open", cx);
    window.until("the secrets", cx, |cx| window.column(3, cx)[0] == "three");
}

#[gpui_kit::test]
async fn deleting_asks_first(cx: &mut TestAppContext) {
    let before = Before::new();
    fill(&before);
    let window = Passwords::open(&before, cx).await;
    window.click(("delete password", 0_usize), cx);
    window.until_seen("delete question", cx);
    window.keys("escape", cx);
    window.let_time_pass(cx);
    assert_eq!(window.table(cx).len(), 4);
    window.click(("delete password", 0_usize), cx);
    window.click_label("Delete", cx);
    window.let_time_pass(cx);
    assert_eq!(window.column(2, cx), ["db:2222", "web", "C:/keys/id"]);
    assert!(before.vault.get(&password("root@api")).unwrap().is_none());
    window.click("delete all", cx);
    window.click_label("Delete", cx);
    window.let_time_pass(cx);
    assert!(window.sees("no passwords", cx));
    assert!(before.vault.get(&password("me@web")).unwrap().is_none());
}

#[gpui_kit::test]
async fn several_are_chosen_with_the_keys_held(cx: &mut TestAppContext) {
    let before = Before::new();
    fill(&before);
    let window = Passwords::open(&before, cx).await;
    window.click(("password row", 0_usize), cx);
    window.in_window(cx, |window, cx| {
        window.click_with_modifiers(("password row", 2_usize), Modifiers::shift(), cx);
    });
    window.click("delete selected", cx);
    window.click_label("Delete", cx);
    window.let_time_pass(cx);
    assert_eq!(window.column(2, cx), ["C:/keys/id"]);
}

#[gpui_kit::test]
async fn a_file_is_written_only_after_a_warning(cx: &mut TestAppContext) {
    let before = Before::new();
    fill(&before);
    before
        .vault
        .put(&password("me@quote"), &secret("a\"b,c"))
        .unwrap();
    before.vault.answer(Confirmed::Yes);
    let window = Passwords::open(&before, cx).await;
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("out.csv");
    fs::write(&path, "mine").unwrap();
    let chosen = path.clone();
    window.click("page Protection", cx);
    window.click("export", cx);
    window.settle(cx);
    window.until_seen("export question", cx);
    assert!(!cx.did_prompt_for_new_path());
    window.click_label("Choose a file…", cx);
    cx.simulate_new_path_selection(|_| Some(chosen));
    window.let_time_pass(cx);
    window.until_seen("replace question", cx);
    assert_eq!(fs::read_to_string(&path).unwrap(), "mine");
    window.click_label("Replace", cx);
    window.let_time_pass(cx);
    let text = fs::read_to_string(&path).unwrap();
    assert!(
        text.contains("\"SSH\",\"you\",\"db:2222\",\"two\"\r\n"),
        "{text}"
    );
    assert!(text.contains("\"a\"\"b,c\""), "{text}");
}

#[gpui_kit::test]
async fn a_credential_in_use_names_its_servers(cx: &mut TestAppContext) {
    let before = Before::new();
    let one = Credential::new("Work".to_owned(), "me".to_owned(), With::Password);
    let id = one.id;
    before
        .vault
        .put(&Entry::Credential(id), &secret("x"))
        .unwrap();
    before
        .vault
        .change(|rules| rules.put_credential(one))
        .unwrap();
    let mut host = before.host("web-01", None);
    host.credential = Some(id);
    let put = Change::Put(host.clone());
    before.hosts().change(|hosts| hosts.apply(put)).unwrap();
    let window = Passwords::open(&before, cx).await;
    window.click("page Credentials", cx);
    assert_eq!(
        window.table(cx)[0][..3],
        ["Work", "me", "Password, 1 server"]
    );
    window.click(("delete password", 0_usize), cx);
    window.until_seen("delete question", cx);
    window.click_label("Delete", cx);
    window.let_time_pass(cx);
    assert!(window.table(cx).is_empty());
    assert!(before.vault.get(&Entry::Credential(id)).unwrap().is_none());
    assert_eq!(
        window.main.hosts(cx).host(host.id).unwrap().credential,
        None
    );
}

#[gpui_kit::test]
async fn a_credential_is_made_and_changed(cx: &mut TestAppContext) {
    let before = Before::new();
    let window = Passwords::open(&before, cx).await;
    window.click("page Credentials", cx);
    window.click("new credential", cx);
    window.until_seen("credential user", cx);
    window.fill("credential user", "me", cx);
    window.click_label("Create", cx);
    assert!(window.sees("wrong credential", cx));
    window.fill("credential secret", "x", cx);
    window.click_label("Create", cx);
    window.let_time_pass(cx);
    let one = before.vault.rules().unwrap().credentials()[0].clone();
    assert_eq!((&*one.name, &*one.user), ("me", "me"));
    window.click(("edit credential", 0_usize), cx);
    window.until_seen("credential name", cx);
    window.fill("credential name", "Work", cx);
    window.click_label("Save", cx);
    window.let_time_pass(cx);
    let entry = Entry::Credential(one.id);
    let kept = before.vault.get(&entry).unwrap().unwrap();
    assert_eq!(kept.reveal(), "x");
    assert_eq!(window.table(cx)[0][0], "Work");
    // A password is no passphrase.
    window.click(("edit credential", 0_usize), cx);
    window.click("with key", cx);
    window.fill("credential key", "C:/keys/id", cx);
    window.click_label("Save", cx);
    window.let_time_pass(cx);
    assert!(before.vault.get(&entry).unwrap().is_none());
    let rules = before.vault.rules().unwrap();
    let with = &rules.credential(one.id).unwrap().with;
    assert_eq!(*with, With::Key("C:/keys/id".into()));
}

#[gpui_kit::test]
async fn everything_moves_to_the_other_place(cx: &mut TestAppContext) {
    let before = Before::new();
    fill(&before);
    let window = Passwords::open(&before, cx).await;
    window.click("page Protection", cx);
    window.click("Encrypted file", cx);
    window.new_master("open", cx);
    window.until("the move", cx, |_| {
        window.vault.rules().unwrap().keeping() == Keeping::File
    });
    window.settle(cx);
    let kept = before.vault.get(&password("me@web")).unwrap().unwrap();
    assert_eq!(kept.reveal(), "one");
    // The file cannot do without it.
    window.click("remove master", cx);
    window.let_time_pass(cx);
    assert!(!window.sees("master password", cx));
    window.click("Windows", cx);
    assert!(window.sees("busy", cx) || window.vault.rules().unwrap().keeping() == Keeping::Windows);
    window.until("the way back", cx, |_| {
        window.vault.rules().unwrap().keeping() == Keeping::Windows
    });
    window.settle(cx);
    window.click("remove master", cx);
    window.unlock("open", cx);
    window.until("no master", cx, |_| {
        !window.vault.rules().unwrap().is_mastered()
    });
    let kept = before.vault.get(&password("me@web")).unwrap().unwrap();
    assert_eq!(kept.reveal(), "one");
}

#[gpui_kit::test]
async fn it_goes_with_the_main_window(cx: &mut TestAppContext) {
    let before = Before::new();
    let window = Passwords::open(&before, cx).await;
    let Passwords {
        window, main, view, ..
    } = window;
    drop(view);
    let (there, handle) = (window.window, main.window);
    drop((window, main));
    cx.update_window(handle, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
    assert!(cx.update_window(there, |_, _, _| {}).is_err());
}

#[gpui_kit::test]
async fn the_pages_count_what_is_kept(cx: &mut TestAppContext) {
    let before = Before::new();
    fill(&before);
    let one = Credential::new("Work".to_owned(), "root".to_owned(), With::Password);
    before
        .vault
        .change(|rules| rules.put_credential(one.clone()))
        .unwrap();
    for name in ["web", "db"] {
        let mut host = before.host(name, None);
        host.credential = Some(one.id);
        let put = Change::Put(host);
        before.hosts().change(|hosts| hosts.apply(put)).unwrap();
    }
    before.host("other", None);
    let window = Passwords::open(&before, cx).await;
    window.view.read_with(cx, |view, cx| {
        assert_eq!(view.counts(cx), [4, 1]);
        let users = view.used_by(&Entry::Credential(one.id), cx);
        assert_eq!(users.unwrap(), "Used by db, web");
    });
}

fn clipboard(cx: &mut TestAppContext) -> Option<String> {
    cx.read_from_clipboard().and_then(|item| item.text())
}

#[gpui_kit::test]
async fn copying_asks_for_the_master_password(cx: &mut TestAppContext) {
    let before = Before::new();
    fill(&before);
    before.vault.set_master(Some(&secret("open"))).unwrap();
    let window = Passwords::open(&before, cx).await;
    window.click(("copy password", 0_usize), cx);
    window.settle(cx);
    window.until_seen("master password", cx);
    assert_eq!(clipboard(cx), None);
    window.unlock("open", cx);
    window.until("the copy", cx, |cx| {
        clipboard(cx).as_deref() == Some("three")
    });
    // It is not shown because of that.
    assert_eq!(window.column(3, cx)[0], "••••••••");
}

#[gpui_kit::test]
async fn a_copied_password_leaves_the_clipboard(cx: &mut TestAppContext) {
    let before = Before::new();
    fill(&before);
    before.vault.answer(Confirmed::Yes);
    let window = Passwords::open(&before, cx).await;
    window.click(("copy password", 0_usize), cx);
    window.settle(cx);
    assert_eq!(clipboard(cx).as_deref(), Some("three"));
    cx.executor().advance_clock(Duration::from_secs(31));
    window.settle(cx);
    assert_ne!(clipboard(cx).as_deref(), Some("three"));
    // What somebody has copied since then is theirs.
    window.click(("copy password", 0_usize), cx);
    window.settle(cx);
    cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string("mine".to_owned()));
    cx.executor().advance_clock(Duration::from_secs(31));
    window.settle(cx);
    assert_eq!(clipboard(cx).as_deref(), Some("mine"));
}

#[gpui_kit::test]
async fn one_is_shown_and_not_the_others(cx: &mut TestAppContext) {
    let before = Before::new();
    fill(&before);
    before.vault.answer(Confirmed::Yes);
    let window = Passwords::open(&before, cx).await;
    window.click(("show password", 1_usize), cx);
    window.settle(cx);
    assert_eq!(window.column(3, cx)[..2], ["••••••••", "two"]);
    window.click(("show password", 1_usize), cx);
    window.settle(cx);
    assert_eq!(window.column(3, cx)[1], "••••••••");
}

#[gpui_kit::test]
async fn a_row_is_deleted_after_a_question(cx: &mut TestAppContext) {
    let before = Before::new();
    fill(&before);
    let window = Passwords::open(&before, cx).await;
    window.click(("delete password", 1_usize), cx);
    window.until_seen("delete question", cx);
    assert_eq!(window.table(cx).len(), 4);
    window.click_label("Delete", cx);
    window.let_time_pass(cx);
    assert_eq!(window.column(2, cx), ["api", "web", "C:/keys/id"]);
}

#[gpui_kit::test]
async fn a_new_credential_reaches_its_servers(cx: &mut TestAppContext) {
    let before = Before::new();
    let [web, db, other] = ["web", "db", "other"].map(|name| before.host(name, None));
    let window = Passwords::open(&before, cx).await;
    window.click("page Credentials", cx);
    window.click("new credential", cx);
    window.until_seen("credential user", cx);
    window.fill("credential user", "me", cx);
    window.fill("credential secret", "x", cx);
    window.click("use for web", cx);
    window.click("use for db", cx);
    window.click_label("Create", cx);
    window.let_time_pass(cx);
    let id = before.vault.rules().unwrap().credentials()[0].id;
    let with = |id, cx: &mut TestAppContext| window.main.hosts(cx).host(id).unwrap().credential;
    assert_eq!(with(web.id, cx), Some(id));
    assert_eq!(with(db.id, cx), Some(id));
    assert_eq!(with(other.id, cx), None);
    // And leaves one of them again.
    window.click(("edit credential", 0_usize), cx);
    window.until_seen("credential user", cx);
    window.click("use for db", cx);
    window.click_label("Save", cx);
    window.let_time_pass(cx);
    assert_eq!(with(web.id, cx), Some(id));
    assert_eq!(with(db.id, cx), None);
}

#[gpui_kit::test]
async fn a_copied_password_does_not_outlive_rmote(cx: &mut TestAppContext) {
    let before = Before::new();
    fill(&before);
    before.vault.answer(Confirmed::Yes);
    let window = Passwords::open(&before, cx).await;
    window.click(("copy password", 0_usize), cx);
    window.settle(cx);
    assert_eq!(clipboard(cx).as_deref(), Some("three"));
    cx.quit();
    assert_ne!(clipboard(cx).as_deref(), Some("three"));
}

#[gpui_kit::test]
async fn enter_does_not_delete_a_password(cx: &mut TestAppContext) {
    let before = Before::new();
    fill(&before);
    let window = Passwords::open(&before, cx).await;
    let count = window.column(3, cx).len();
    window.click(("delete password", 0_usize), cx);
    window.settle(cx);
    window.keys("enter", cx);
    window.settle(cx);
    assert_eq!(window.column(3, cx).len(), count);
}
