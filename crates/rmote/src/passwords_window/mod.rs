//! Everything that is remembered for signing in: by which rules, where, and what it is. The
//! secrets come here only when the user has shown who they are, and go again soon.

mod credential;
mod master;
mod table;

use std::{
    collections::HashMap, fs::File, io::Write as _, path::Path, rc::Rc, sync::Arc, time::Duration,
};

use gpui_kit::{
    App, AppContext as _, Context, Div, Entity, FocusHandle, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, Styled as _, Subscription, Task, TestSupportExt as _,
    UniformListScrollHandle, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, StyledExt as _, TitleBar, WindowExt as _,
        button::{Button, ButtonVariant, ButtonVariants as _},
        checkbox::Checkbox,
        h_flex,
        input::{Input, InputEvent, InputState},
        notification::Notification,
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
    motion::Entrance,
    theme, unlock,
};
use table::Row;

/// So long secrets stay in sight.
const SHOWN: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tab {
    Passwords,
    Credentials,
}

type Act = Arc<dyn Fn(&Vault) -> Result<(), VaultError> + Send + Sync>;
type Then = Rc<dyn Fn(&mut PasswordsWindow, &mut Window, &mut Context<PasswordsWindow>)>;

pub struct PasswordsWindow {
    keeper: Entity<Keeper>,
    library: Entity<Library>,
    tab: Tab,
    search: Entity<InputState>,
    /// The column, and whether it goes backwards.
    order: (usize, bool),
    chosen: Vec<Entry>,
    /// Where a range begins.
    anchor: usize,
    /// `None` for one that cannot be read.
    shown: Option<HashMap<Entry, Option<Secret>>>,
    hiding: Option<Task<()>>,
    /// What takes a while.
    busy: Option<&'static str>,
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
            order: (0, false),
            chosen: Vec::new(),
            anchor: 0,
            shown: None,
            hiding: None,
            busy: None,
            entrance: Entrance::default(),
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

    fn show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.shown.is_some() {
            self.hide(cx);
            return;
        }
        let then: Then = Rc::new(|this, window, cx| this.read_secrets(window, cx));
        self.prove(
            "RMote is about to show your saved passwords.",
            then,
            window,
            cx,
        );
    }

    fn read_secrets(&self, window: &mut Window, cx: &mut Context<Self>) {
        let reading = self.keeper.update(cx, |keeper, cx| {
            let read = |vault: &Vault| {
                let rules = vault.rules()?;
                let one = |entry: &Entry| (entry.clone(), vault.get(entry).ok().flatten());
                Ok(rules.entries().iter().map(one).collect::<HashMap<_, _>>())
            };
            keeper.work(read, cx)
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(secrets) = reading.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.shown = Some(secrets);
                this.hiding = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(SHOWN).await;
                    let _ = this.update(cx, |this, cx| this.hide(cx));
                }));
                cx.notify();
            });
        })
        .detach();
    }

    fn hide(&mut self, cx: &mut Context<Self>) {
        self.shown = None;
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

    fn ask_to_delete(&mut self, all: bool, window: &mut Window, cx: &mut Context<Self>) {
        let entries: Vec<Entry> = if all {
            let rules = self.rules(cx);
            match self.tab {
                Tab::Passwords => {
                    let entries = rules.entries().iter();
                    let is_one = |entry: &&Entry| !matches!(entry, Entry::Credential(_));
                    entries.filter(is_one).cloned().collect()
                }
                Tab::Credentials => {
                    let all = rules.credentials().iter();
                    all.map(|one| Entry::Credential(one.id)).collect()
                }
            }
        } else {
            self.chosen.clone()
        };
        if entries.is_empty() {
            return;
        }
        let (one, many) = match self.tab {
            Tab::Passwords => ("saved password", "saved passwords"),
            Tab::Credentials => ("credential", "credentials"),
        };
        let title = match entries.len() {
            1 => format!("Delete this {one}?"),
            count => format!("Delete {count} {many}?"),
        };
        let users = self.users(&entries, cx);
        let names: Vec<_> = users.iter().map(|host| host.name.clone()).collect();
        let text = if names.is_empty() {
            "RMote asks for it the next time it is needed.".to_owned()
        } else {
            let names = names.join(", ");
            format!("These servers sign in with it, and will ask again: {names}.")
        };
        let view = cx.entity();
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let (view, entries) = (view.clone(), entries.clone());
            dialog
                .confirm()
                .width(theme::QUESTION_WIDTH)
                .title(title.clone())
                .ok_text("Delete")
                .ok_variant(ButtonVariant::Danger)
                .cancel_text("Cancel")
                .child(
                    div()
                        .id("delete question")
                        .test_support()
                        .text_sm()
                        .child(text.clone()),
                )
                .on_ok(move |_, window, cx| {
                    view.update(cx, |this, cx| this.delete(entries.clone(), window, cx));
                    true
                })
        });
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

    /// How many passwords, keys and credentials there are, and servers that sign in with one.
    pub fn counts(&self, cx: &App) -> [usize; 4] {
        let rules = self.rules(cx);
        let count =
            |fits: fn(&Entry) -> bool| rules.entries().iter().filter(|one| fits(one)).count();
        let hosts = self.library.read(cx).hosts().hosts().iter();
        [
            count(|one| matches!(one, Entry::Password { .. })),
            count(|one| matches!(one, Entry::Passphrase { .. })),
            rules.credentials().len(),
            hosts.filter(|host| host.credential.is_some()).count(),
        ]
    }

    fn render_tiles(&self, cx: &App) -> impl IntoElement + use<> {
        let colors = cx.theme();
        let about = [
            (IconName::KeyRound, "Server passwords", colors.primary),
            (IconName::FileKey, "Key passphrases", colors.success),
            (IconName::UserRound, "Credentials", colors.magenta),
            (IconName::Server, "Servers using them", colors.cyan),
        ];
        let tiles = about.into_iter().zip(self.counts(cx));
        h_flex()
            .id("tiles")
            .test_support()
            .flex_none()
            .gap_3()
            .children(tiles.map(|((icon, label, color), count)| {
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_3()
                    .px_3()
                    .py_2()
                    .rounded(colors.radius)
                    .border_1()
                    .border_color(colors.border)
                    .bg(colors.muted)
                    .child(Icon::new(icon).flex_none().text_color(color))
                    .child(
                        v_flex()
                            .min_w_0()
                            .child(div().text_lg().font_semibold().child(count.to_string()))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(theme::SMALL_TEXT)
                                    .text_color(colors.muted_foreground)
                                    .child(label),
                            ),
                    )
            }))
    }

    fn line(label: &'static str, cx: &App) -> Div {
        h_flex()
            .flex_wrap()
            .gap_3()
            .child(Self::faint(label, cx).w(theme::PORT_WIDTH).flex_none())
    }

    fn render_rules(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let rules = self.rules(cx);
        let policies = [
            (Policy::Ask, "Ask"),
            (Policy::Always, "Always"),
            (Policy::Never, "Never"),
        ];
        let places = [
            (Keeping::Windows, "Windows Credential Manager"),
            (Keeping::File, "Encrypted file"),
        ];
        let is_mastered = rules.is_mastered();
        let must_stay = rules.keeping() == Keeping::File;
        v_flex()
            .gap_3()
            .child(
                Self::line("Save passwords", cx)
                    .child(Self::choose(
                        "policy",
                        policies,
                        rules.policy,
                        |this, policy, window, cx| {
                            this.change(move |rules| rules.policy = policy, window, cx);
                        },
                        cx,
                    ))
                    .child(
                        Checkbox::new("saves passphrases")
                            .label("Save passphrases of SSH keys as well")
                            .checked(rules.saves_passphrases)
                            .on_click(cx.listener(|this, is_on: &bool, window, cx| {
                                let is_on = *is_on;
                                this.change(
                                    move |rules| rules.saves_passphrases = is_on,
                                    window,
                                    cx,
                                );
                            })),
                    ),
            )
            .child(
                Self::line("Keep them in", cx)
                    .child(Self::choose(
                        "place",
                        places,
                        rules.keeping(),
                        Self::keep_in,
                        cx,
                    ))
                    .children(self.busy.map(|busy| {
                        div()
                            .id("busy")
                            .test_support()
                            .text_color(cx.theme().muted_foreground)
                            .child(busy)
                    })),
            )
            .child(
                Self::line("Master password", cx)
                    .child(
                        Button::new("set master")
                            .label(if is_mastered { "Change…" } else { "Set…" })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.set_master(window, cx);
                            })),
                    )
                    .when(is_mastered, |line| {
                        line.child(
                            Button::new("remove master")
                                .label("Remove…")
                                .disabled(must_stay)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.remove_master(window, cx);
                                })),
                        )
                    })
                    .when(!is_mastered, |line| {
                        line.child(Self::faint(
                            "Asked before passwords are shown or exported. Servers do not need it.",
                            cx,
                        ))
                    }),
            )
    }

    fn render_buttons(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let is_empty = self.rows(cx).is_empty();
        let chosen = self.chosen.len();
        h_flex()
            .flex_wrap()
            .gap_2()
            .when(self.tab == Tab::Credentials, |buttons| {
                buttons
                    .child(
                        Button::new("new credential")
                            .primary()
                            .label("New…")
                            .on_click(
                                cx.listener(|_, _, window, cx| credential::open(None, window, cx)),
                            ),
                    )
                    .child(
                        Button::new("edit credential")
                            .label("Edit…")
                            .disabled(chosen != 1)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.edit_credential(window, cx);
                            })),
                    )
            })
            .child(
                Button::new("show passwords")
                    .label(if self.shown.is_some() {
                        "Hide passwords"
                    } else {
                        "Show passwords"
                    })
                    .disabled(is_empty && self.shown.is_none())
                    .on_click(cx.listener(|this, _, window, cx| this.show(window, cx))),
            )
            .child(
                Button::new("delete selected")
                    .label("Delete selected")
                    .disabled(chosen == 0)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.ask_to_delete(false, window, cx);
                    })),
            )
            .child(
                Button::new("delete all")
                    .label("Delete all")
                    .disabled(is_empty)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.ask_to_delete(true, window, cx);
                    })),
            )
            .child(
                Button::new("export")
                    .label("Export to file…")
                    .disabled(self.rules(cx).entries().is_empty())
                    .on_click(cx.listener(|this, _, window, cx| this.export(window, cx))),
            )
            .children(self.render_never(cx))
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
                .label(format!("Ask again where I said never ({count})"))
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
        let tabs = [
            (Tab::Passwords, "Passwords"),
            (Tab::Credentials, "Credentials"),
        ];
        let set = |this: &mut Self, tab, _: &mut Window, cx: &mut Context<Self>| {
            this.tab = tab;
            this.order = (0, false);
            this.chosen.clear();
            cx.notify();
        };
        let problem = self.keeper.read(cx).problem().cloned();
        let colors = cx.theme();
        v_flex()
            .id("passwords window")
            .size_full()
            .track_focus(&self.focus)
            .bg(colors.background)
            .text_color(colors.foreground)
            .text_sm()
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
                    .child(self.render_tiles(cx))
                    .child(self.render_rules(cx))
                    .children(problem.map(|problem| {
                        div()
                            .id("problem")
                            .test_support()
                            .text_color(colors.danger)
                            .child(problem)
                    }))
                    .child(
                        h_flex()
                            .gap_3()
                            .child(Self::choose("tabs", tabs, self.tab, set, cx))
                            .child(
                                div()
                                    .id("search passwords")
                                    .test_support()
                                    .flex_1()
                                    .min_w_0()
                                    .child(Input::new(&self.search).aria_label("Search")),
                            ),
                    )
                    .child(self.render_table(cx))
                    .child(self.render_buttons(cx)),
            )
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
