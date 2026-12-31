//! Everything that is remembered for signing in: by which rules, where, and what it is. The
//! secrets come here only when the user has shown who they are, and go again soon.

mod credential;
mod master;
mod table;

use std::{
    collections::HashMap, fs::File, io::Write as _, path::Path, rc::Rc, sync::Arc, time::Duration,
};

use gpui_kit::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Div, Entity, FocusHandle, Global,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, TestSupportExt as _,
    UniformListScrollHandle, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, StyledExt as _, TitleBar, WindowExt as _,
        button::{Button, ButtonVariant, ButtonVariants as _},
        dialog::DialogFooter,
        h_flex,
        input::{Input, InputEvent, InputState},
        notification::Notification,
        switch::Switch,
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
};
use rmote_core::{
    Change, Confirmed, Entry, Host, Keeping, Passwords, Policy, Secret, Vault, VaultError,
};

use crate::{
    controls::{self, Segment, Segments},
    keeper::Keeper,
    library::Library,
    motion::{Entrance, Slider},
    popup, theme, unlock,
};
use table::Row;

/// So long secrets stay in sight.
const SHOWN: Duration = Duration::from_secs(60);
/// So long a copied one stays in the clipboard.
const COPIED: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tab {
    Passwords,
    Credentials,
    Protection,
}

impl Tab {
    const ALL: [Self; 3] = [Self::Passwords, Self::Credentials, Self::Protection];

    fn name(self) -> &'static str {
        match self {
            Self::Passwords => "Saved",
            Self::Credentials => "Credentials",
            Self::Protection => "Protection",
        }
    }

    fn icon(self) -> IconName {
        match self {
            Self::Passwords => IconName::Lock,
            Self::Credentials => IconName::Users,
            Self::Protection => IconName::Shield,
        }
    }
}

type Act = Arc<dyn Fn(&Vault) -> Result<(), VaultError> + Send + Sync>;
type Then = Rc<dyn Fn(&mut PasswordsWindow, &mut Window, &mut Context<PasswordsWindow>)>;

pub struct PasswordsWindow {
    keeper: Entity<Keeper>,
    library: Entity<Library>,
    tab: Tab,
    search: Entity<InputState>,
    chosen: Vec<Entry>,
    /// Where a range begins.
    anchor: usize,
    /// Those in sight. `None` for one that cannot be read.
    shown: HashMap<Entry, Option<Secret>>,
    hiding: Option<Task<()>>,
    /// What takes a while.
    busy: Option<&'static str>,
    slider: Slider,
    backdrop: Entity<crate::effects::Backdrop>,
    entrance: Entrance<Tab>,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl PasswordsWindow {
    pub fn new(
        keeper: Entity<Keeper>,
        library: Entity<Library>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search"));
        // Another window may have changed something.
        keeper.update(cx, |keeper, cx| keeper.look(cx));
        let subscriptions = vec![
            cx.observe(&keeper, |this, keeper, cx| {
                let rules = keeper.read(cx).rules();
                let is_there = |entry: &Entry| match entry {
                    Entry::Credential(id) => rules.credential(*id).is_some(),
                    _ => rules.entries().contains(entry),
                };
                this.chosen.retain(is_there);
                cx.notify();
            }),
            cx.observe(&library, |_, _, cx| cx.notify()),
            cx.subscribe(&search, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    // Nothing is deleted that is out of sight.
                    this.chosen.clear();
                    cx.notify();
                }
            }),
        ];
        Self {
            keeper,
            library,
            tab: Tab::Passwords,
            search,
            chosen: Vec::new(),
            anchor: 0,
            shown: HashMap::new(),
            hiding: None,
            busy: None,
            slider: Slider::default(),
            entrance: Entrance::default(),
            backdrop: crate::effects::Backdrop::new(false, cx),
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        }
    }

    /// What stands in the table.
    pub fn table(&self, cx: &App) -> Vec<[String; 4]> {
        let rows = self.rows(cx);
        let text = |row: Row| {
            let secret = self.secret(&row.entry, row.is_kept).0.to_string();
            let [first, second, third] = row.cells;
            [first, second, third, secret]
        };
        rows.into_iter().map(text).collect()
    }

    fn rules<'a>(&self, cx: &'a App) -> &'a Passwords {
        self.keeper.read(cx).rules()
    }

    /// Does something with the vault, and asks for the master password when it needs it.
    fn run(
        &mut self,
        busy: &'static str,
        act: Act,
        then: Then,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.busy = Some(busy);
        cx.notify();
        let doing = act.clone();
        let working = self
            .keeper
            .update(cx, |keeper, cx| keeper.work(move |vault| doing(vault), cx));
        cx.spawn_in(window, async move |this, cx| {
            let done = working.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = None;
                cx.notify();
                match done {
                    Ok(()) => then(this, window, cx),
                    Err(VaultError::Locked) => {
                        let view = cx.entity();
                        let again = move |is_open: bool, window: &mut Window, cx: &mut App| {
                            if is_open {
                                view.update(cx, |this, cx| {
                                    this.run(busy, act.clone(), then.clone(), window, cx);
                                });
                            }
                        };
                        let why = "These passwords come from another computer. Enter their master password.";
                        unlock::ask(why, &this.keeper, again, window, cx);
                    }
                    Err(error) => {
                        let text = format!("It was not done: {error}");
                        window.push_notification(Notification::warning(text), cx);
                    }
                }
            });
        })
        .detach();
    }

    fn change(
        &mut self,
        act: impl Fn(&mut Passwords) + Send + Sync + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let act: Act = Arc::new(move |vault| vault.change(|rules| act(rules)).map(drop));
        self.run("Saving…", act, Rc::new(|_, _, _| {}), window, cx);
    }

    /// Goes on only when it is the user who sits here.
    fn prove(
        &mut self,
        why: &'static str,
        then: Then,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Another window may have set a master password.
        let then: Then = Rc::new(move |this, window, cx| {
            this.prove_now(why, then.clone(), window, cx);
        });
        self.run("Looking…", Arc::new(|_| Ok(())), then, window, cx);
    }

    fn prove_now(
        &mut self,
        why: &'static str,
        then: Then,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let view = cx.entity();
        if self.rules(cx).is_mastered() {
            let then = move |is_open: bool, window: &mut Window, cx: &mut App| {
                if is_open {
                    view.update(cx, |this, cx| then(this, window, cx));
                }
            };
            unlock::ask(why, &self.keeper, then, window, cx);
            return;
        }
        let asking = self.keeper.update(cx, |keeper, cx| {
            keeper.work(|vault| Ok(vault.confirm(why)), cx)
        });
        cx.spawn_in(window, async move |this, cx| {
            let said = asking.await.unwrap_or(Confirmed::No);
            let _ = this.update_in(cx, |this, window, cx| match said {
                Confirmed::Yes => then(this, window, cx),
                Confirmed::No => {}
                Confirmed::Impossible => {
                    let why = "Windows Hello is not set up here, so RMote cannot tell that it is \
                               you. A master password can.";
                    master::ask(false, why, then, window, cx);
                }
            });
        })
        .detach();
    }

    // Showing.

    /// Shows these, or hides them when they are in sight.
    fn show(&mut self, entries: Vec<Entry>, window: &mut Window, cx: &mut Context<Self>) {
        if entries.iter().any(|entry| self.shown.contains_key(entry)) {
            self.shown.retain(|entry, _| !entries.contains(entry));
            cx.notify();
            return;
        }
        let then: Then = Rc::new(move |this, window, cx| {
            this.read_secrets(entries.clone(), window, cx, |this, secrets, _, cx| {
                this.shown.extend(secrets);
                this.hiding = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(SHOWN).await;
                    let _ = this.update(cx, |this, cx| this.hide(cx));
                }));
                cx.notify();
            });
        });
        self.prove("RMote is about to show a saved password.", then, window, cx);
    }

    fn read_secrets(
        &self,
        entries: Vec<Entry>,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, HashMap<Entry, Option<Secret>>, &mut Window, &mut Context<Self>)
        + 'static,
    ) {
        let reading = self.keeper.update(cx, |keeper, cx| {
            let read = move |vault: &Vault| {
                let one = |entry: Entry| {
                    let secret = vault.get(&entry).ok().flatten();
                    (entry, secret)
                };
                Ok(entries.into_iter().map(one).collect::<HashMap<_, _>>())
            };
            keeper.work(read, cx)
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(secrets) = reading.await else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| then(this, secrets, window, cx));
        })
        .detach();
    }

    fn copy(&mut self, entry: Entry, window: &mut Window, cx: &mut Context<Self>) {
        let then: Then = Rc::new(move |this, window, cx| {
            this.read_secrets(vec![entry.clone()], window, cx, |_, secrets, window, cx| {
                let secret = secrets.into_values().next().flatten();
                let note = if let Some(secret) = secret {
                    copy_for_a_while(secret, cx);
                    Notification::success("Copied. It leaves the clipboard in 30 seconds")
                } else {
                    Notification::warning("This password cannot be read")
                };
                window.push_notification(note, cx);
            });
        });
        self.prove("RMote is about to copy a saved password.", then, window, cx);
    }

    fn hide(&mut self, cx: &mut Context<Self>) {
        self.shown.clear();
        self.hiding = None;
        cx.notify();
    }

    // Deleting.

    /// The servers that sign in with one of these.
    fn users(&self, entries: &[Entry], cx: &App) -> Vec<Host> {
        let hosts = self.library.read(cx).hosts();
        let of = |entry: &Entry| match entry {
            Entry::Credential(id) => hosts.with_credential(*id),
            _ => Vec::new(),
        };
        entries.iter().flat_map(of).cloned().collect()
    }

    fn ask_to_delete(&self, entries: Vec<Entry>, window: &mut Window, cx: &mut Context<Self>) {
        let rules = self.rules(cx);
        let is_credential = matches!(entries.first(), Some(Entry::Credential(_)));
        let title = match &*entries {
            [] => return,
            [entry] => {
                let [first, user, place] = table::cells(entry, rules);
                match entry {
                    Entry::Password { .. } => format!("Delete the password of {user} on {place}?"),
                    Entry::Root { .. } => {
                        format!("Delete the password of {user} for sudo on {place}?")
                    }
                    Entry::Passphrase { .. } => "Delete this passphrase?".to_owned(),
                    Entry::Credential(_) => format!("Delete the {} {place}?", first.to_lowercase()),
                }
            }
            all if is_credential => format!("Delete {} credentials?", all.len()),
            all => format!("Delete {} saved passwords?", all.len()),
        };
        let users = self.users(&entries, cx);
        let names: Vec<_> = users.iter().map(|host| host.name.clone()).collect();
        let what = match (is_credential, entries.len()) {
            (true, 1) => "The credential and its password",
            (true, _) => "The credentials and their passwords",
            (false, 1) => "The saved password",
            (false, _) => "The saved passwords",
        };
        let mut goes = vec![SharedString::from(what)];
        if !names.is_empty() {
            goes.push(
                format!(
                    "The sign-in of {}: RMote asks there again",
                    names.join(", ")
                )
                .into(),
            );
        }
        let stays = [
            "The servers in the list".into(),
            "The accounts there".into(),
        ];
        let main = cx.focus_handle();
        let focus = main.clone();
        let view = cx.entity();
        window.open_alert_dialog(cx, move |dialog, _, cx| {
            let (view, entries) = (view.clone(), entries.clone());
            dialog
                .confirm()
                .width(theme::QUESTION_WIDTH)
                .title(title.clone())
                .child(
                    div()
                        .id("delete question")
                        .test_support()
                        .text_sm()
                        .child(popup::fate(&goes, &stays, cx)),
                )
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("delete for good")
                                .danger()
                                .outline()
                                .label("Delete")
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    view.update(cx, |this, cx| {
                                        this.delete(entries.clone(), window, cx);
                                    });
                                }),
                        )
                        .child(
                            Button::new("keep them")
                                .primary()
                                .track_focus(&main)
                                .label("Cancel")
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        ),
                )
                // Enter keeps them.
                .on_ok(|_, _, _| true)
        });
        window.defer(cx, move |window, cx| focus.focus(window, cx));
    }

    fn delete(&mut self, entries: Vec<Entry>, window: &mut Window, cx: &mut Context<Self>) {
        let going = entries.clone();
        let act: Act = Arc::new(move |vault| {
            going.iter().try_for_each(|entry| match entry {
                Entry::Credential(id) => vault.remove_credential(*id),
                _ => vault.forget(entry),
            })
        });
        let then: Then = Rc::new(move |this, _, cx| {
            // They would point at nothing.
            let users = this.users(&entries, cx);
            this.library.update(cx, |library, cx| {
                for mut host in users {
                    host.credential = None;
                    library.change(Change::Put(host), cx);
                }
            });
        });
        self.run("Deleting…", act, then, window, cx);
    }

    // Exporting.

    fn export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let then: Then = Rc::new(|_, window, cx| Self::warn(window, cx));
        self.prove(
            "RMote is about to export your saved passwords.",
            then,
            window,
            cx,
        );
    }

    fn warn(window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.entity();
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let view = view.clone();
            dialog
                .confirm()
                .width(theme::QUESTION_WIDTH)
                .title("Export passwords as they are?")
                .ok_text("Choose a file…")
                .cancel_text("Cancel")
                .child(div().id("export question").test_support().text_sm().child(
                    "The file is not encrypted: whoever opens it can read every password. \
                     Delete it as soon as you do not need it.",
                ))
                .on_ok(move |_, window, cx| {
                    view.update(cx, |this, cx| this.choose_file(window, cx));
                    true
                })
        });
    }

    fn choose_file(&self, window: &mut Window, cx: &mut Context<Self>) {
        let folder = std::env::home_dir().unwrap_or_default();
        let chosen = cx.prompt_for_new_path(&folder, Some("rmote-passwords.csv"));
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(path))) = chosen.await {
                let path = path.into();
                let _ = this.update_in(cx, |this, window, cx| {
                    this.write_file(path, false, window, cx);
                });
            }
        })
        .detach();
    }

    fn write_file(
        &mut self,
        path: Arc<Path>,
        replaces: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let file = path.clone();
        let writing = self.keeper.update(cx, |keeper, cx| {
            keeper.work(move |vault| write_all(vault, &file, replaces), cx)
        });
        cx.spawn_in(window, async move |this, cx| {
            let written = writing.await;
            let _ = this.update_in(cx, |_, window, cx| match written {
                Ok(count) => {
                    let text = format!("{count} passwords are in {}", path.display());
                    window.push_notification(Notification::success(text), cx);
                }
                Err(VaultError::Io(error)) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    Self::ask_to_replace(path, window, cx);
                }
                Err(error) => {
                    let text = format!("The passwords were not exported: {error}");
                    window.push_notification(Notification::warning(text), cx);
                }
            });
        })
        .detach();
    }

    fn ask_to_replace(path: Arc<Path>, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.entity();
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let (view, path) = (view.clone(), path.clone());
            let text = format!("{} is there already.", path.display());
            dialog
                .confirm()
                .width(theme::QUESTION_WIDTH)
                .title("Replace this file?")
                .ok_text("Replace")
                .ok_variant(ButtonVariant::Danger)
                .cancel_text("Cancel")
                .child(
                    div()
                        .id("replace question")
                        .test_support()
                        .text_sm()
                        .child(text),
                )
                .on_ok(move |_, window, cx| {
                    view.update(cx, |this, cx| {
                        this.write_file(path.clone(), true, window, cx)
                    });
                    true
                })
        });
    }

    // Rules.

    fn keep_in(&mut self, keeping: Keeping, window: &mut Window, cx: &mut Context<Self>) {
        if self.rules(cx).keeping() == keeping {
            return;
        }
        let act: Act = Arc::new(move |vault| vault.move_to(keeping));
        let then: Then = Rc::new(move |this, window, cx| {
            this.run(
                "Moving your passwords…",
                act.clone(),
                Rc::new(|_, _, _| {}),
                window,
                cx,
            );
        });
        // Only what is encrypted by a master password can be moved.
        if self.rules(cx).is_mastered() {
            then(self, window, cx);
        } else {
            let why = "The encrypted file needs a master password.";
            master::ask(false, why, then, window, cx);
        }
    }

    // How it looks.

    fn faint(text: impl Into<SharedString>, cx: &App) -> Div {
        div()
            .text_color(cx.theme().muted_foreground)
            .child(text.into())
    }

    fn choose<T: Copy + PartialEq + 'static>(
        id: &'static str,
        all: impl IntoIterator<Item = (T, &'static str)>,
        chosen: T,
        set: fn(&mut Self, T, &mut Window, &mut Context<Self>),
        cx: &Context<Self>,
    ) -> Segments {
        let view = cx.entity();
        let choices = all.into_iter().map(|(one, label)| {
            let view = view.clone();
            Segment::new(label, one == chosen, move |window, cx| {
                view.update(cx, |this, cx| set(this, one, window, cx));
            })
        });
        controls::segments(id, choices)
    }

    /// How many are saved, and how many credentials there are.
    pub fn counts(&self, cx: &App) -> [usize; 2] {
        let rules = self.rules(cx);
        let entries = rules.entries().iter();
        let saved = entries.filter(|one| !matches!(one, Entry::Credential(_)));
        [saved.count(), rules.credentials().len()]
    }

    fn render_pages(&self, cx: &Context<Self>) -> AnyElement {
        let view = cx.entity();
        let [saved, credentials] = self.counts(cx);
        let pages = Tab::ALL.map(|tab| {
            let view = view.clone();
            let count = match tab {
                Tab::Passwords => Some(saved),
                Tab::Credentials => Some(credentials),
                Tab::Protection => None,
            };
            controls::Page {
                id: format!("page {}", tab.name()).into(),
                icon: tab.icon(),
                label: tab.name(),
                is_shown: self.tab == tab,
                is_marked: false,
                note: count.map(|count| count.to_string().into()),
                pick: Box::new(move |cx| {
                    view.update(cx, |this, cx| {
                        this.tab = tab;
                        this.chosen.clear();
                        cx.notify();
                    });
                }),
            }
        });
        controls::pages(&self.slider, pages, cx)
    }

    fn render_protection(&self, cx: &Context<Self>) -> Div {
        let rules = self.rules(cx);
        let policies = [
            (Policy::Ask, "Ask me"),
            (Policy::Always, "Save it"),
            (Policy::Never, "Never save"),
        ];
        let policies = Self::choose(
            "policy",
            policies,
            rules.policy,
            |this, policy, window, cx| {
                this.change(move |rules| rules.policy = policy, window, cx);
            },
            cx,
        );
        let phrases = Switch::new("saves passphrases")
            .accessibility_label("Also save passphrases of keys")
            .checked(rules.saves_passphrases)
            .on_click(cx.listener(|this, is_on: &bool, window, cx| {
                let is_on = *is_on;
                this.change(move |rules| rules.saves_passphrases = is_on, window, cx);
            }));
        let places = [
            (Keeping::Windows, "Windows"),
            (Keeping::File, "Encrypted file"),
        ];
        let places = Self::choose("place", places, rules.keeping(), Self::keep_in, cx);
        let is_mastered = rules.is_mastered();
        let must_stay = rules.keeping() == Keeping::File;
        let master = h_flex()
            .gap_2()
            .child(
                Button::new("set master")
                    .label(if is_mastered { "Change…" } else { "Set…" })
                    .on_click(cx.listener(|this, _, window, cx| this.set_master(window, cx))),
            )
            .when(is_mastered, |buttons| {
                buttons.child(
                    Button::new("remove master")
                        .label("Remove…")
                        .disabled(must_stay)
                        .on_click(
                            cx.listener(|this, _, window, cx| this.remove_master(window, cx)),
                        ),
                )
            });
        let export = Button::new("export")
            .label("Export…")
            .disabled(rules.entries().is_empty())
            .on_click(cx.listener(|this, _, window, cx| this.export(window, cx)));
        let never = self.render_never(cx).map(|button| {
            let hint = match rules.never.len() {
                1 => "1 server is not asked about".to_owned(),
                count => format!("{count} servers are not asked about"),
            };
            controls::setting("Servers where I said never", hint, button, cx)
        });
        v_flex()
            .child(controls::setting(
                "After a sign-in with a new password",
                "For servers where you have not decided yet",
                policies,
                cx,
            ))
            .child(controls::setting(
                "Also save passphrases of keys",
                "So that a key opens without a question",
                phrases,
                cx,
            ))
            .child(controls::setting(
                "Master password",
                "Asked before RMote shows a password. Servers never need it",
                master,
                cx,
            ))
            .child(controls::setting(
                "Where they are kept",
                "In the Credential Manager of Windows, or in an encrypted file to carry along",
                places,
                cx,
            ))
            .children(never)
            .child(controls::setting(
                "Take them out",
                "Writes all passwords into a file that everybody can read. Careful",
                export,
                cx,
            ))
    }

    fn render_buttons(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let rows = self.rows(cx);
        let kept = rows.iter().filter(|row| row.is_kept);
        let entries: Vec<_> = kept.map(|row| row.entry.clone()).collect();
        let all: Vec<_> = rows.into_iter().map(|row| row.entry).collect();
        let (is_empty, has_secrets) = (all.is_empty(), !entries.is_empty());
        let chosen = self.chosen.clone();
        h_flex()
            .flex_none()
            .gap_2()
            .when(self.tab == Tab::Credentials, |buttons| {
                buttons.child(
                    controls::main_action("new credential")
                        .icon(IconName::Plus)
                        .label("New credential")
                        .on_click(cx.listener(|this, _, window, cx| {
                            credential::open(None, this.library.clone(), window, cx);
                        })),
                )
            })
            .child(div().flex_1())
            .when(chosen.len() > 1, |buttons| {
                buttons.child(
                    Button::new("delete selected")
                        .label(format!("Delete {} selected…", chosen.len()))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.ask_to_delete(chosen.clone(), window, cx);
                        })),
                )
            })
            .when(has_secrets, |buttons| {
                buttons.child(
                    Button::new("show passwords")
                        .label(if self.shown.is_empty() {
                            "Show all"
                        } else {
                            "Hide all"
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if this.shown.is_empty() {
                                this.show(entries.clone(), window, cx);
                            } else {
                                this.hide(cx);
                            }
                        })),
                )
            })
            .when(!is_empty, |buttons| {
                buttons.child(
                    Button::new("delete all")
                        .label("Delete all…")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.ask_to_delete(all.clone(), window, cx);
                        })),
                )
            })
    }

    /// The way back from "Never for this server".
    fn render_never(&self, cx: &Context<Self>) -> Option<Button> {
        let rules = self.rules(cx);
        let count = rules.never.len();
        let names = rules.never.iter().map(|entry| {
            let [_, user, server] = table::cells(entry, rules);
            format!("{user} {server}").trim().to_owned()
        });
        let names = names.collect::<Vec<_>>().join("\n");
        (count > 0).then(|| {
            Button::new("ask again")
                .label("Ask again")
                .tooltip(names)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.change(|rules| rules.never.clear(), window, cx);
                }))
        })
    }
}

impl Render for PasswordsWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.entrance.update(self.tab, window, cx);
        let problem = self.keeper.read(cx).problem().cloned();
        let colors = cx.theme();
        v_flex()
            .id("passwords window")
            .size_full()
            .track_focus(&self.focus)
            .bg(colors.background)
            .text_color(colors.foreground)
            .text_sm()
            .relative()
            .child(crate::effects::Backdrop::behind(&self.backdrop))
            .child(
                TitleBar::new()
                    .h(theme::TITLE_BAR_HEIGHT)
                    .child(div().font_medium().child("Passwords")),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .p_4()
                    .gap_4()
                    .child(
                        h_flex()
                            .flex_none()
                            .gap_3()
                            .h(theme::CONTROL_HEIGHT)
                            .child(
                                Self::faint("RMote types them for you when you connect", cx)
                                    .flex_1()
                                    .min_w_0()
                                    .truncate(),
                            )
                            .children(
                                self.busy
                                    .map(|busy| Self::faint(busy, cx).id("busy").test_support()),
                            )
                            .when(self.tab != Tab::Protection, |line| {
                                line.child(
                                    div()
                                        .id("search passwords")
                                        .test_support()
                                        .flex_none()
                                        .w(theme::PASSWORD_SEARCH)
                                        .child(
                                            Input::new(&self.search)
                                                .prefix(Icon::new(IconName::Search))
                                                .aria_label("Search"),
                                        ),
                                )
                            }),
                    )
                    .children(problem.map(|problem| {
                        div()
                            .id("problem")
                            .test_support()
                            .text_color(colors.danger)
                            .child(problem)
                    }))
                    .child(
                        h_flex()
                            .flex_1()
                            .min_h_0()
                            .items_stretch()
                            .gap_5()
                            .child(self.render_pages(cx))
                            .child(if self.tab == Tab::Protection {
                                v_flex()
                                    .id("protection")
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_y_scroll()
                                    .child(self.entrance.page(self.render_protection(cx)))
                                    .into_any_element()
                            } else {
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap_3()
                                    .child(self.render_table(cx))
                                    .child(self.render_buttons(cx))
                                    .into_any_element()
                            }),
                    ),
            )
    }
}

/// Whatever is copied afterwards stays. It goes on when the window is closed meanwhile.
/// What was copied last, until it has left the clipboard.
#[derive(Default)]
struct Copied {
    secret: Option<Secret>,
    /// Tells a second time of the same one from the first.
    count: usize,
}

impl Global for Copied {}

fn copy_for_a_while(secret: Secret, cx: &mut App) {
    if !cx.has_global::<Copied>() {
        // Nobody would do it afterwards.
        cx.on_app_quit(|cx| {
            forget_copied(cx);
            std::future::ready(())
        })
        .detach();
    }
    cx.write_to_clipboard(ClipboardItem::new_string(secret.reveal().to_owned()));
    let copied = cx.default_global::<Copied>();
    copied.secret = Some(secret);
    copied.count += 1;
    let count = copied.count;
    cx.spawn(async move |cx| {
        cx.background_executor().timer(COPIED).await;
        cx.update(|cx| {
            if cx.default_global::<Copied>().count == count {
                forget_copied(cx);
            }
        });
    })
    .detach();
}

/// Unless something else is in the clipboard by now.
fn forget_copied(cx: &mut App) {
    let Some(secret) = cx.default_global::<Copied>().secret.take() else {
        return;
    };
    let now = cx.read_from_clipboard().and_then(|item| item.text());
    if now.as_deref() == Some(secret.reveal()) {
        cx.write_to_clipboard(ClipboardItem::new_string(String::new()));
    }
}

/// Never over a file that is there, unless the user has said so. How many there were.
fn write_all(vault: &Vault, path: &Path, replaces: bool) -> Result<usize, VaultError> {
    let rules = vault.rules()?;
    let mut lines = "kind,user,server,password\r\n".to_owned();
    let mut count = 0;
    for entry in rules.entries() {
        let Some(secret) = vault.get(entry)? else {
            continue;
        };
        let [kind, user, server] = table::cells(entry, &rules);
        let parts = [&*kind, &*user, &*server, secret.reveal()];
        lines += &parts.map(quoted).join(",");
        lines += "\r\n";
        count += 1;
    }
    // Everything is read before the old file is gone.
    let mut file = if replaces {
        File::create(path)?
    } else {
        File::create_new(path)?
    };
    file.write_all(lines.as_bytes())?;
    Ok(count)
}

fn quoted(text: &str) -> String {
    format!("\"{}\"", text.replace('"', "\"\""))
}
