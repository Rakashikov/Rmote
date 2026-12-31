//! What a right click offers in the statistics, and what comes of it.

use std::{rc::Rc, time::Duration};

use gpui_kit::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Entity, InteractiveElement as _,
    IntoElement, ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _,
    Task, TestSupportExt as _, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, StyledExt as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        dialog::DialogFooter,
        h_flex,
        menu::{PopupMenu, PopupMenuItem},
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
};
use rmote_core::{
    Act, Raised, RemotePath, Thing, Undone, Unraised, Written,
    insight::{Container, Force, Listener, Service},
    pulse::Program,
};

use super::{StatisticsWindow, tables::Menu};
use crate::{controls, popup, raise_dialog, statistics::Page, theme};

/// So long good news is there.
const GOOD_NEWS: Duration = Duration::from_secs(8);

/// Something that only the main window can do.
pub enum Wanted {
    Folder(RemotePath),
    /// A terminal that begins with this command.
    Shell(String),
}

/// What the user wants done.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Order {
    pub thing: Thing,
    pub act: Act,
    /// As the list calls it.
    pub name: SharedString,
}

impl Order {
    /// `nginx was not stopped`
    fn done(&self, is_done: bool) -> String {
        let word = match self.act {
            Act::Start => "started",
            Act::Stop => "stopped",
            Act::Restart => "restarted",
        };
        let not = if is_done { "" } else { "not " };
        format!("{} was {not}{word}", self.name)
    }

    fn verb(&self) -> &'static str {
        match self.act {
            Act::Start => "Start",
            Act::Stop => "Stop",
            Act::Restart => "Restart",
        }
    }
}

type View = Entity<StatisticsWindow>;

/// A service or a container that something can be done with.
#[derive(Clone)]
pub(super) struct Subject {
    pub thing: Thing,
    pub name: String,
    pub about: String,
    pub runs: bool,
}

impl Subject {
    pub fn service(one: &Service) -> Self {
        Self {
            thing: Thing::Service(one.name.clone()),
            name: one.name.clone(),
            about: one.about.clone(),
            runs: matches!(&*one.state, "active" | "activating" | "reloading"),
        }
    }

    pub fn container(tool: &str, one: &Container) -> Self {
        Self {
            thing: Thing::Container {
                tool: tool.to_owned(),
                id: one.id.clone(),
            },
            name: one.name.clone(),
            about: format!("{}, {}", one.image, one.status),
            runs: one.runs(),
        }
    }

    pub fn order(&self, act: Act) -> Order {
        Order {
            thing: self.thing.clone(),
            act,
            name: self.name.clone().into(),
        }
    }
}

fn item(
    view: &View,
    icon: IconName,
    label: &'static str,
    act: impl Fn(&mut StatisticsWindow, &mut Window, &mut Context<StatisticsWindow>) + 'static,
) -> PopupMenuItem {
    let view = view.clone();
    PopupMenuItem::new(label)
        .icon(Icon::new(icon))
        .on_click(move |_, window, cx| view.update(cx, |this, cx| act(this, window, cx)))
}

fn copy(label: &'static str, text: impl Into<String>) -> PopupMenuItem {
    let text = text.into();
    PopupMenuItem::new(label)
        .icon(Icon::new(IconName::Copy))
        .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.clone())))
}

/// Start, stop and what else both services and containers have.
fn acts(menu: PopupMenu, view: &View, subject: &Subject) -> PopupMenu {
    let runs = subject.runs;
    let one = |act: Act, icon: IconName, label: &'static str, is_there: bool| {
        let order = subject.order(act);
        item(view, icon, label, move |this, window, cx| {
            this.begin(&order, window, cx);
        })
        .disabled(!is_there)
    };
    let (of, title) = (
        subject.thing.clone(),
        SharedString::from(subject.name.clone()),
    );
    let log = item(
        view,
        IconName::FileText,
        "Show Log",
        move |this, window, cx| {
            this.show_log(of.clone(), title.clone(), None, window, cx);
        },
    );
    menu.item(one(Act::Start, IconName::Play, "Start", !runs))
        .item(one(Act::Stop, IconName::Square, "Stop…", runs))
        .item(one(Act::Restart, IconName::RotateCw, "Restart…", true))
        .separator()
        .item(log)
}

pub(super) fn of_service(view: &View, service: &Service) -> Menu {
    let (view, subject) = (view.clone(), Subject::service(service));
    Rc::new(move |menu, _| {
        acts(menu, &view, &subject).item(copy("Copy Name", subject.name.clone()))
    })
}

pub(super) fn of_container(view: &View, tool: &str, container: &Container) -> Menu {
    let (view, runs) = (view.clone(), container.runs());
    let id = container.id.clone();
    let subject = Subject::container(tool, container);
    // What the server calls a number goes into a command only if it is one.
    let is_id = !id.is_empty() && id.chars().all(|it| it.is_ascii_hexdigit());
    let command =
        format!("{tool} exec -it {id} sh -c 'command -v bash >/dev/null && exec bash || exec sh'");
    Rc::new(move |menu, _| {
        let command = command.clone();
        let shell = item(
            &view,
            IconName::SquareTerminal,
            "Open Shell",
            move |_, _, cx| {
                cx.emit(Wanted::Shell(command.clone()));
            },
        );
        acts(menu, &view, &subject)
            .item(shell.disabled(!runs || !is_id))
            .item(copy("Copy ID", id.clone()))
    })
}

/// Where the program is, as far as its command says it.
fn folder_of(command: &str) -> Option<RemotePath> {
    let program = command.split_whitespace().next()?;
    let path = RemotePath::new(program.trim_end_matches(':'));
    program.starts_with('/').then(|| path.parent())?
}

pub(super) fn of_program(view: &View, program: &Program) -> Menu {
    let (view, key) = (view.clone(), (program.pid, program.started));
    let command = program.command.clone();
    Rc::new(move |menu, _| {
        let end = |label: &'static str, icon: IconName, force: Force| {
            item(&view, icon, label, move |this, window, cx| {
                this.choose(key, cx);
                this.ask_to_end(Some(force), window, cx);
            })
        };
        let folder = folder_of(&command);
        let is_known = folder.is_some();
        let open = item(
            &view,
            IconName::FolderOpen,
            "Open Its Folder",
            move |_, _, cx| {
                if let Some(folder) = folder.clone() {
                    cx.emit(Wanted::Folder(folder));
                }
            },
        );
        menu.item(end("End…", IconName::X, Force::Term))
            .item(end("Force End…", IconName::OctagonX, Force::Kill))
            .separator()
            .item(open.disabled(!is_known))
            .item(copy("Copy PID", key.0.to_string()))
            .item(copy("Copy Command", command.clone()))
    })
}

pub(super) fn of_place(view: &View, place: &str) -> Menu {
    let (view, place) = (view.clone(), place.to_owned());
    Rc::new(move |menu, _| {
        let folder = RemotePath::new(&*place);
        let open = item(
            &view,
            IconName::FolderOpen,
            "Open in Files",
            move |_, _, cx| {
                cx.emit(Wanted::Folder(folder.clone()));
            },
        );
        menu.item(open).item(copy("Copy Path", place.clone()))
    })
}

pub(super) fn of_address(address: &str) -> Menu {
    let address = address.to_owned();
    Rc::new(move |menu, _| menu.item(copy("Copy Address", address.clone())))
}

pub(super) fn of_listener(view: &View, listener: &Listener) -> Menu {
    let (view, program) = (view.clone(), listener.program.clone());
    let address = format!("{}:{}", listener.address, listener.port);
    Rc::new(move |menu, _| {
        let is_known = program.is_some();
        let program = program.clone().unwrap_or_default();
        let show = item(
            &view,
            IconName::List,
            "Show Process",
            move |this, window, cx| {
                this.show(Page::Processes, window, cx);
                let (search, program) = (this.search.clone(), program.clone());
                search.update(cx, |search, cx| search.set_value(program, window, cx));
            },
        );
        menu.item(show.disabled(!is_known))
            .item(copy("Copy Address", address.clone()))
    })
}

impl StatisticsWindow {
    pub(super) fn choose(&mut self, key: (u32, u64), cx: &mut Context<Self>) {
        self.chosen = Some(key);
        self.forget_notice();
        cx.notify();
    }

    /// What others would notice is asked first.
    pub(super) fn begin(&mut self, order: &Order, window: &mut Window, cx: &mut Context<Self>) {
        if order.act == Act::Start {
            self.act(order.clone(), window, cx);
        } else {
            self.ask_to_act(order, window, cx);
        }
    }

    pub(super) fn forget_notice(&mut self) {
        (self.notice, self.root_wish, self.passing) = (None, None, None);
    }

    /// Good news is read once, and goes. Bad news stays until it is closed.
    pub(super) fn tell(
        &mut self,
        notice: impl Into<SharedString>,
        is_good: bool,
        cx: &mut Context<Self>,
    ) {
        self.notice = Some(notice.into());
        self.passing = is_good.then(|| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(GOOD_NEWS).await;
                let _ = this.update(cx, |this, cx| {
                    this.notice = None;
                    // It was ended, and nobody asks for it any more.
                    if this.chosen(cx).is_none() {
                        this.chosen = None;
                    }
                    cx.notify();
                });
            })
        });
        cx.notify();
    }

    /// What can be done with the chosen one.
    pub(super) fn render_picked(
        &self,
        picked: Option<Subject>,
        kind: &str,
        cx: &Context<Self>,
    ) -> AnyElement {
        let colors = cx.theme();
        let card = popup::card(cx).flex_none();
        let Some(subject) = picked else {
            let text = format!("Click a {kind} to start or to stop it, or to read its log.");
            let text = div().text_color(colors.muted_foreground).child(text);
            return card.child(text).into_any_element();
        };
        let is_off = !self.known(cx).works(cx) || self.is_acting;
        let button = |id: &'static str, label: &'static str, icon: IconName, act: Act| {
            let order = subject.order(act);
            controls::action(id)
                .icon(icon)
                .label(label)
                .disabled(is_off)
                .on_click(cx.listener(move |this, _, window, cx| this.begin(&order, window, cx)))
        };
        let (thing, name) = (
            subject.thing.clone(),
            SharedString::from(subject.name.clone()),
        );
        card.child(
            h_flex()
                .gap_3()
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().font_semibold().child(subject.name.clone()))
                        .child(
                            div()
                                .truncate()
                                .text_color(colors.muted_foreground)
                                .child(subject.about.clone()),
                        ),
                )
                .child(
                    controls::action("log chosen")
                        .icon(IconName::FileText)
                        .label("Show log")
                        .disabled(is_off)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.show_log(thing.clone(), name.clone(), None, window, cx);
                        })),
                )
                .child(if subject.runs {
                    button("stop chosen", "Stop…", IconName::Square, Act::Stop)
                } else {
                    button("start chosen", "Start", IconName::Play, Act::Start)
                })
                .child(button(
                    "restart chosen",
                    "Restart…",
                    IconName::RotateCw,
                    Act::Restart,
                )),
        )
        .into_any_element()
    }

    /// Enter leaves it as it is.
    fn ask_to_act(&self, order: &Order, window: &mut Window, cx: &mut Context<Self>) {
        let safe = cx.focus_handle();
        let focus = safe.clone();
        let (view, order) = (cx.entity().downgrade(), order.clone());
        let server = self.known(cx).name(cx);
        window.open_alert_dialog(cx, move |dialog, _, cx| {
            let (icon, kind) = match order.thing {
                Thing::Service(_) => (IconName::Cog, "service"),
                Thing::Container { .. } => (IconName::Container, "container"),
            };
            let text = if order.act == Act::Stop {
                "Whoever uses it now loses it, until somebody starts it again."
            } else {
                "Whoever uses it now loses it for a moment."
            };
            let (view, wanted) = (view.clone(), order.clone());
            let yes = Button::new("act on it")
                .danger()
                .label(order.verb())
                .on_click(move |_, window, cx| {
                    window.close_dialog(cx);
                    let wanted = wanted.clone();
                    let _ = view.update(cx, |this, cx| this.act(wanted, window, cx));
                });
            dialog
                .width(theme::QUESTION_WIDTH)
                .title(format!("{} {}?", order.verb(), order.name))
                .child(
                    v_flex()
                        .gap_3()
                        .child(controls::subject(
                            icon,
                            cx.theme().warning,
                            order.name.clone(),
                            format!("A {kind} on {server}").into(),
                            cx,
                        ))
                        .child(text),
                )
                .footer(
                    DialogFooter::new().child(yes).child(
                        Button::new("leave it")
                            .primary()
                            .track_focus(&safe)
                            .label("Leave it")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    ),
                )
                .on_ok(|_, _, _| true)
        });
        window.defer(cx, move |window, cx| focus.focus(window, cx));
    }

    fn sends(
        &self,
        order: &Order,
        raised: Option<&Raised>,
        cx: &App,
    ) -> Option<impl Future<Output = Result<(), Undone>> + use<>> {
        let connection = self.known(cx).connection()?;
        let asks = |session: &rmote_core::Session| session.act(&order.thing, order.act, raised);
        connection.read(cx).asks(asks)
    }

    fn act(&mut self, order: Order, window: &mut Window, cx: &mut Context<Self>) {
        // One after the other: the second may be the opposite of the first.
        if self.is_acting {
            return;
        }
        let Some(sending) = self.sends(&order, None, cx) else {
            self.tell("There is no connection.", false, cx);
            return;
        };
        self.is_acting = true;
        self.root_wish = None;
        self.tell(format!("{} {}…", order.verb(), order.name), false, cx);
        cx.spawn_in(window, async move |this, cx| {
            let done = sending.await;
            let _ = this.update(cx, |this, cx| this.hear(order, done, cx));
        })
        .detach();
        cx.notify();
    }

    fn hear(&mut self, order: Order, done: Result<(), Undone>, cx: &mut Context<Self>) {
        self.is_acting = false;
        let notice = match &done {
            Ok(()) => format!("{}.", order.done(true)),
            Err(Undone::Unknown) => {
                format!("The server did not answer. Maybe {}.", order.done(true))
            }
            Err(why) => format!("{}: {why}", order.done(false)),
        };
        self.tell(notice, done.is_ok(), cx);
        self.root_wish = matches!(done, Err(Undone::NeedsRoot(_))).then_some(order);
        self.statistics.update(cx, |this, cx| this.look_now(cx));
        cx.notify();
    }

    fn act_as_root(&mut self, order: Order, window: &mut Window, cx: &mut Context<Self>) {
        let Some(connection) = self.known(cx).connection() else {
            return;
        };
        let view = cx.entity().downgrade();
        let attempt = move |raised: Raised, cx: &mut App| {
            let sending = view.update(cx, |this, cx| {
                this.is_acting = true;
                this.sends(&order, Some(&raised), cx)
            });
            let (view, order) = (view.clone(), order.clone());
            cx.spawn(async move |cx| {
                let done = match sending {
                    Ok(Some(sending)) => sending.await,
                    _ => Err(Undone::Unknown),
                };
                let (refusal, done) = match done {
                    Err(Undone::Unraised(why)) => (Err(why), None),
                    done => match raise_dialog::unproven(&raised) {
                        Some(why) => (Err(why), None),
                        None => (Ok(()), Some(done)),
                    },
                };
                let _ = view.update(cx, |this, cx| {
                    this.is_acting = false;
                    if let Some(done) = done {
                        this.knows_root(raised, cx);
                        this.hear(order, done, cx);
                    }
                });
                refusal
            })
        };
        let why = "RMote does only this one thing as root, through sudo.";
        raise_dialog::raise(&connection, why, Rc::new(attempt), window, cx);
    }

    /// The next time it needs no question.
    pub(super) fn knows_root(&self, raised: Raised, cx: &mut Context<Self>) {
        if let Some(connection) = self.known(cx).connection() {
            connection.update(cx, |it, _| it.knows_root(raised));
        }
    }

    /// The programs have a place of their own for it.
    pub(super) fn render_notice(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let notice = self
            .notice
            .clone()
            .filter(|_| self.page != Page::Processes)?;
        let card = popup::card(cx)
            .id("notice")
            .test_support()
            .flex_none()
            .flex_row()
            .items_center()
            .gap_3()
            .child(div().flex_1().min_w_0().child(notice))
            .when_some(self.root_wish.clone(), |card, order| {
                card.child(
                    controls::action("act as root")
                        .icon(IconName::Shield)
                        .label("Do it as root…")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.act_as_root(order.clone(), window, cx);
                        })),
                )
            })
            .child(
                controls::icon("close notice")
                    .icon(IconName::X)
                    .tooltip("Close")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.forget_notice();
                        cx.notify();
                    })),
            );
        Some(card.into_any_element())
    }

    fn reads_log(
        &self,
        thing: &Thing,
        raised: Option<&Raised>,
        cx: &App,
    ) -> Option<impl Future<Output = Result<Written, Undone>> + use<>> {
        let connection = self.known(cx).connection()?;
        connection
            .read(cx)
            .asks(|session| session.written_by(thing, raised))
    }

    pub(super) fn show_log(
        &self,
        thing: Thing,
        name: SharedString,
        raised: Option<&Raised>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(reading) = self.reads_log(&thing, raised, cx) else {
            return;
        };
        let owner = cx.entity().downgrade();
        let view = cx.new(|_| LogView {
            owner,
            thing,
            name: name.clone(),
            written: None,
            reading: None,
        });
        view.update(cx, |view, cx| view.read(reading, cx));
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(format!("Log of {name}"))
                .w(theme::LOG_WIDTH)
                .child(view.clone())
        });
    }
}

struct LogView {
    owner: gpui_kit::WeakEntity<StatisticsWindow>,
    thing: Thing,
    name: SharedString,
    written: Option<Result<Written, Undone>>,
    reading: Option<Task<()>>,
}

impl LogView {
    fn read(
        &mut self,
        reading: impl Future<Output = Result<Written, Undone>> + 'static,
        cx: &mut Context<Self>,
    ) {
        self.reading = Some(cx.spawn(async move |this, cx| {
            let written = reading.await;
            let _ = this.update(cx, |this, cx| {
                this.written = Some(written);
                this.reading = None;
                cx.notify();
            });
        }));
    }

    fn read_as_root(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let Some(connection) = owner.read(cx).known(cx).connection() else {
            return;
        };
        let (view, thing) = (cx.entity().downgrade(), self.thing.clone());
        let attempt = move |raised: Raised, cx: &mut App| -> Task<Result<(), Unraised>> {
            let reading = owner.read(cx).reads_log(&thing, Some(&raised), cx);
            let (view, owner) = (view.clone(), owner.clone());
            cx.spawn(async move |cx| {
                let written = match reading {
                    Some(reading) => reading.await,
                    None => Err(Undone::Unknown),
                };
                if let Err(Undone::Unraised(why)) = written {
                    return Err(why);
                }
                if let Some(why) = raise_dialog::unproven(&raised) {
                    return Err(why);
                }
                owner.update(cx, |it, cx| it.knows_root(raised, cx));
                let _ = view.update(cx, |this, cx| {
                    this.written = Some(written);
                    cx.notify();
                });
                Ok(())
            })
        };
        let why = "RMote reads only this log as root, through sudo.";
        raise_dialog::raise(&connection, why, Rc::new(attempt), window, cx);
    }
}

impl gpui_kit::Render for LogView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme();
        let (text, needs_root) = match &self.written {
            None => ("Reading…".to_owned(), false),
            Some(Ok(written)) if written.text.is_empty() => (
                format!("{} has written nothing.", self.name),
                written.is_partial,
            ),
            Some(Ok(written)) => (written.text.clone(), written.is_partial),
            Some(Err(why)) => (why.to_string(), matches!(why, Undone::NeedsRoot(_))),
        };
        // The newest is what the user looks for.
        let lines: Vec<_> = text.lines().rev().map(str::to_owned).collect();
        let all = text.clone();
        v_flex()
            .gap_3()
            .text_sm()
            .child(
                div()
                    .text_color(colors.muted_foreground)
                    .child("The newest line first, 400 at most."),
            )
            .child(
                v_flex()
                    .id("log")
                    .test_support()
                    .h(theme::LOG_HEIGHT)
                    .p_3()
                    .overflow_y_scroll()
                    .rounded(colors.radius)
                    .bg(colors.muted)
                    .font_family(colors.mono_font_family.clone())
                    .text_size(theme::SMALL_TEXT)
                    .children(lines.into_iter().map(|line| div().flex_none().child(line))),
            )
            .child(
                h_flex()
                    .gap_2()
                    .when(needs_root, |foot| {
                        foot.child(
                            controls::action("log as root")
                                .icon(IconName::Shield)
                                .label("Read it as root…")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.read_as_root(window, cx);
                                })),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_color(colors.muted_foreground)
                                .child("Not everything is shown to you"),
                        )
                    })
                    .when(!needs_root, |foot| foot.child(div().flex_1()))
                    .child(
                        controls::action("copy log")
                            .icon(IconName::Copy)
                            .label("Copy")
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(all.clone()));
                            }),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folder_of_a_program_is_known_only_from_a_whole_path() {
        let folder = |command: &str| folder_of(command).map(|it| it.to_string());
        assert_eq!(
            folder("/usr/sbin/nginx -g daemon").as_deref(),
            Some("/usr/sbin")
        );
        assert_eq!(folder("nginx: worker process"), None);
        assert_eq!(folder("[kworker/0:1]"), None);
        assert_eq!(folder(""), None);
    }
}
