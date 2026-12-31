//! Finds a command that is kept, fills it in, and types or runs it.

use std::{fs, io};

use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FocusHandle, InteractiveElement as _,
    IntoElement, ParentElement as _, PathPromptOptions, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, TestSupportExt as _, WeakEntity,
    Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, StyledExt as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        checkbox::Checkbox,
        dialog::DialogEntrance,
        h_flex,
        input::{Input, InputEvent, InputState, MoveDown, MoveUp, Textarea, TextareaState},
        notification::Notification,
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
};
use rmote_core::{Field, Snippet, StoreError, Where, fields, fill, import};

use crate::{
    controls::{self, Segment, segments},
    snippets::{self, Held},
    terminal_view::TerminalView,
    theme,
    workspace::Workspace,
};

/// More is no list of commands.
const LARGEST: u64 = 4 * 1024 * 1024;

/// The server in sight.
#[derive(Clone)]
struct Here {
    id: u64,
    name: SharedString,
    folder: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Question {
    Run,
    Delete,
}

/// Where the user wants to go from a form that is not saved.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Leave {
    Close,
    Row(usize),
    New,
}

enum Page {
    Fill,
    Ask(Question),
    Edit(Box<Form>),
}

struct Form {
    /// As it was.
    before: Snippet,
    leaving: Option<Leave>,
    /// 0 for a new one.
    id: u64,
    name: Entity<InputState>,
    command: Entity<TextareaState>,
    note: Entity<InputState>,
    place: Where,
    asks: bool,
    _subscriptions: Vec<Subscription>,
}

struct Open {
    field: Field,
    input: Entity<InputState>,
    _subscription: Subscription,
}

pub(crate) struct SnippetsWindow {
    workspace: WeakEntity<Workspace>,
    /// Where they go. Without a terminal they can only be changed.
    view: Option<Entity<TerminalView>>,
    here: Option<Here>,
    search: Entity<InputState>,
    shows_all: bool,
    found: Vec<Snippet>,
    chosen: usize,
    /// The one whose fields these are.
    filled: Option<(u64, String)>,
    open: Vec<Open>,
    page: Page,
    /// The answer that does nothing.
    safe: FocusHandle,
    scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl Workspace {
    /// With a command it begins with a new snippet.
    pub(crate) fn show_snippets(
        &mut self,
        command: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if window.has_active_dialog(cx) {
            return;
        }
        snippets::refresh(cx);
        let view = self.active_view();
        let id = view.as_ref().and_then(|_| self.host_in_sight(cx));
        let host = id.and_then(|id| self.library().read(cx).hosts().host(id));
        let here = host.map(|host| Here {
            id: host.id,
            name: host.name.clone().into(),
            folder: host.folder.clone(),
        });
        let workspace = cx.weak_entity();
        let shown = cx.new(|cx| SnippetsWindow::new(workspace, view, here, window, cx));
        let inside = shown.clone();
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .close_button(false)
                .entrance(DialogEntrance::default())
                .w(theme::SNIPPETS_WIDTH)
                .p_0()
                // Enter goes on to the next field.
                .on_ok(|_, _, _| false)
                .on_cancel({
                    let inside = inside.clone();
                    move |_, _, cx| inside.update(cx, |this, cx| this.may_go(Leave::Close, cx))
                })
                .child(inside.clone())
        });
        shown.update(cx, |this, cx| match command {
            Some(command) => {
                let snippet = Snippet {
                    command,
                    ..Snippet::default()
                };
                this.edit(&snippet, window, cx);
            }
            None => this.search_again(window, cx),
        });
    }
}

impl SnippetsWindow {
    fn new(
        workspace: WeakEntity<Workspace>,
        view: Option<Entity<TerminalView>>,
        here: Option<Here>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Name or command"));
        let subscriptions = vec![
            cx.subscribe_in(&search, window, |this, _, event, window, cx| match event {
                InputEvent::Change => {
                    this.chosen = 0;
                    this.look(window, cx);
                }
                InputEvent::PressEnter { secondary, .. } => {
                    this.go_on(None, *secondary, window, cx);
                }
                _ => {}
            }),
            cx.observe_global_in::<Held>(window, |this, window, cx| this.look(window, cx)),
        ];
        let mut this = Self {
            workspace,
            view,
            here,
            search,
            shows_all: false,
            found: Vec::new(),
            chosen: 0,
            filled: None,
            open: Vec::new(),
            page: Page::Fill,
            safe: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            _subscriptions: subscriptions,
        };
        this.look(window, cx);
        this
    }

    fn search_again(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.search
            .update(cx, |search, cx| search.focus(window, cx));
    }

    fn look(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let all = snippets::all(cx);
        let here = self.here.as_ref();
        let fitting: Vec<_> = if self.shows_all {
            all.all().iter().collect()
        } else {
            let folder = here.and_then(|here| here.folder.as_deref());
            all.for_place(folder, here.map(|here| here.id))
        };
        let part = self.search.read(cx).value().to_lowercase();
        let has_words = |one: &&Snippet| {
            let text = format!("{}\n{}\n{}", one.name, one.command, one.note).to_lowercase();
            part.split_whitespace().all(|word| text.contains(word))
        };
        self.found = fitting.into_iter().filter(has_words).cloned().collect();
        self.choose(self.chosen, window, cx);
    }

    fn snippet(&self) -> Option<&Snippet> {
        self.found.get(self.chosen)
    }

    fn choose(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.chosen = ix.min(self.found.len().saturating_sub(1));
        self.scroll.scroll_to_item(self.chosen);
        let now = self.snippet().map(|one| (one.id, one.command.clone()));
        if self.filled != now {
            let open = now.iter().flat_map(|(_, command)| fields(command));
            self.open = open
                .enumerate()
                .map(|(ix, field)| {
                    let value = field.value.clone();
                    let input = cx.new(|cx| InputState::new(window, cx).default_value(value));
                    let subscription =
                        cx.subscribe_in(&input, window, move |this, _, event, window, cx| {
                            match event {
                                InputEvent::PressEnter { secondary, .. } => {
                                    this.go_on(Some(ix), *secondary, window, cx);
                                }
                                InputEvent::Change => cx.notify(),
                                _ => {}
                            }
                        });
                    Open {
                        field,
                        input,
                        _subscription: subscription,
                    }
                })
                .collect();
            self.filled = now;
            // It was about the other one.
            if let Page::Ask(_) = self.page {
                self.page = Page::Fill;
            }
        }
        cx.notify();
    }

    /// Enter goes from field to field, and ends with the command.
    fn go_on(
        &mut self,
        from: Option<usize>,
        runs: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let next = from.map_or(0, |ix| ix + 1);
        match self.open.get(next) {
            Some(next) if !runs => next.input.update(cx, |input, cx| input.focus(window, cx)),
            _ => self.finish(runs, window, cx),
        }
    }

    fn empty(&self, cx: &App) -> Option<&Open> {
        let is_empty = |one: &&Open| !one.field.is_raw && one.input.read(cx).value().is_empty();
        self.open.iter().find(is_empty)
    }

    /// Or the field that can not be filled in safely.
    fn pieces(&self, cx: &App) -> Result<Vec<(String, bool)>, String> {
        let values = self.open.iter().map(|one| {
            let value = one.input.read(cx).value().to_string();
            (one.field.name.clone(), value)
        });
        let values: Vec<_> = values.collect();
        let command = self.snippet().map(|one| one.command.as_str());
        fill(command.unwrap_or_default(), &values)
    }

    fn finish(&mut self, runs: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(snippet) = self.snippet() else {
            return;
        };
        let asks = snippet.asks;
        if self.view.is_none() {
            return;
        }
        if let Some(empty) = self.empty(cx) {
            let input = empty.input.clone();
            input.update(cx, |input, cx| input.focus(window, cx));
        } else if self.pieces(cx).is_err() {
            // The window says why.
        } else if runs && asks {
            self.ask(Question::Run, window, cx);
        } else {
            self.send(runs, window, cx);
        }
    }

    fn send(&self, runs: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.view.clone() else {
            return;
        };
        let Ok(pieces) = self.pieces(cx) else {
            return;
        };
        let command: String = pieces.into_iter().map(|(text, _)| text).collect();
        window.close_dialog(cx);
        window.focus(&view.read(cx).focus(), cx);
        // It may ask something: in a dialog after this one.
        window.defer(cx, move |window, cx| {
            view.update(cx, |view, cx| view.insert(&command, runs, window, cx));
        });
    }

    fn ask(&mut self, question: Question, window: &mut Window, cx: &mut Context<Self>) {
        self.page = Page::Ask(question);
        let safe = self.safe.clone();
        window.defer(cx, move |window, cx| safe.focus(window, cx));
        cx.notify();
    }

    fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.page = Page::Fill;
        self.search_again(window, cx);
        cx.notify();
    }

    fn edit(&mut self, snippet: &Snippet, window: &mut Window, cx: &mut Context<Self>) {
        let line = |text: &str, hint: &'static str, window: &mut Window, cx: &mut Context<Self>| {
            let text = text.to_owned();
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(hint)
                    .default_value(text)
            })
        };
        let name = line(&snippet.name, "Restart the shop", window, cx);
        let note = line(&snippet.note, "What it is good for", window, cx);
        let text = snippet.command.clone();
        let command = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("systemctl restart {{service=nginx}}")
                .default_value(text)
        });
        let subscriptions = vec![
            // The button waits for both.
            cx.observe(&name, |_, _, cx| cx.notify()),
            cx.observe(&command, |_, _, cx| cx.notify()),
            cx.subscribe_in(&name, window, |this, _, event, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    this.save(window, cx);
                }
            }),
        ];
        let first = name.clone();
        window.defer(cx, move |window, cx| {
            first.update(cx, |name, cx| name.focus(window, cx));
        });
        self.page = Page::Edit(Box::new(Form {
            before: snippet.clone(),
            leaving: None,
            id: snippet.id,
            name,
            command,
            note,
            place: snippet.place.clone(),
            asks: snippet.asks,
            _subscriptions: subscriptions,
        }));
        cx.notify();
    }

    /// `false` when something would be lost. Then the form asks.
    fn may_go(&mut self, to: Leave, cx: &mut Context<Self>) -> bool {
        let Page::Edit(form) = &mut self.page else {
            return true;
        };
        let before = Snippet {
            name: form.before.name.trim().to_owned(),
            command: form.before.command.trim().to_owned(),
            note: form.before.note.trim().to_owned(),
            ..form.before.clone()
        };
        if form.written(cx) == before {
            return true;
        }
        // Escape once more goes back to it.
        form.leaving = (form.leaving != Some(to)).then_some(to);
        cx.notify();
        false
    }

    /// The question about the form is answered.
    fn go(&mut self, saves: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Page::Edit(form) = &mut self.page else {
            return;
        };
        let Some(to) = form.leaving.take() else {
            return;
        };
        // Saving sorts the list anew.
        let aim = match to {
            Leave::Row(ix) => self.found.get(ix).map(|one| one.id),
            _ => None,
        };
        if saves && !self.save(window, cx) {
            return;
        }
        match to {
            Leave::Close => window.close_dialog(cx),
            Leave::New => self.edit(&Snippet::default(), window, cx),
            Leave::Row(_) => {
                self.back(window, cx);
                let ix = self.found.iter().position(|one| Some(one.id) == aim);
                self.choose(ix.unwrap_or(self.chosen), window, cx);
            }
        }
    }

    /// `false` when something is missing.
    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Page::Edit(form) = &self.page else {
            return false;
        };
        let mut snippet = form.written(cx);
        if snippet.id == 0 {
            snippet.id = Snippet::new_id();
        }
        if snippet.name.is_empty() || snippet.command.is_empty() {
            return false;
        }
        let id = snippet.id;
        snippets::change(cx, move |all| {
            all.put(snippet.clone());
        });
        // It shall be in sight, wherever it belongs.
        self.search
            .update(cx, |search, cx| search.set_value("", window, cx));
        self.back(window, cx);
        self.look(window, cx);
        let find = |this: &Self| this.found.iter().position(|one| one.id == id);
        if find(self).is_none() {
            self.shows_all = true;
            self.look(window, cx);
        }
        self.choose(find(self).unwrap_or_default(), window, cx);
        true
    }

    fn delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.snippet().map(|one| one.id) {
            snippets::change(cx, move |all| all.remove(id));
            self.look(window, cx);
        }
        self.back(window, cx);
    }

    fn export(&self, window: &mut Window, cx: &mut Context<Self>) {
        let text = snippets::all(cx).export();
        let folder = std::env::home_dir().unwrap_or_default();
        let chosen = cx.prompt_for_new_path(&folder, Some("rmote-snippets.json"));
        cx.spawn_in(window, async move |_, cx| {
            let Ok(Ok(Some(path))) = chosen.await else {
                return;
            };

            let file = path.clone();
            // Windows has asked already whether an old one may go.
            let writing = cx
                .background_executor()
                .spawn(async move { fs::write(file, text) });
            let note = match writing.await {
                Ok(()) => Notification::success(format!("Written to {}", path.display())),
                Err(error) => Notification::warning(format!("Nothing was written: {error}")),
            };
            let _ = cx.update(|window, cx| window.push_notification(note, cx));
        })
        .detach();
    }

    fn import(window: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose a file with snippets".into()),
        });
        cx.spawn_in(window, async move |_, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let reading = cx.background_executor().spawn(async move { read(&path) });
            let read = reading.await;
            let _ = cx.update(|window, cx| {
                let note = match read {
                    Ok(new) => {
                        // The same numbers in this window and in the file.
                        let new: Vec<_> = new
                            .into_iter()
                            .map(|one| Snippet {
                                id: Snippet::new_id(),
                                ..one
                            })
                            .collect();
                        let count = snippets::all(cx).add(new.clone());
                        snippets::change(cx, move |all| {
                            all.add(new.clone());
                        });
                        Notification::success(match count {
                            0 => "All of them are here already".to_owned(),
                            1 => "1 snippet was added".to_owned(),
                            count => format!("{count} snippets were added"),
                        })
                    }
                    Err(error) => {
                        Notification::warning(format!("This file cannot be read: {error}"))
                    }
                };
                window.push_notification(note, cx);
            });
        })
        .detach();
    }

    fn name_of(&self, place: &Where, cx: &App) -> SharedString {
        match place {
            Where::Everywhere => "Everywhere".into(),
            Where::Folder(name) => name.clone().into(),
            Where::Host(id) => {
                let known = self.here.as_ref().filter(|here| here.id == *id);
                let name = known.map(|here| here.name.clone()).or_else(|| {
                    let workspace = self.workspace.upgrade()?;
                    let library = workspace.read(cx).library().read(cx);
                    Some(library.hosts().host(*id)?.name.clone().into())
                });
                name.unwrap_or_else(|| "A server that is gone".into())
            }
        }
    }

    fn render_row(&self, ix: usize, snippet: &Snippet, cx: &Context<Self>) -> AnyElement {
        let colors = cx.theme();
        let place = match &snippet.place {
            Where::Everywhere => None,
            place => Some(self.name_of(place, cx)),
        };
        h_flex()
            .id(SharedString::from(format!("snippet {}", snippet.name)))
            .test_support()
            .flex_none()
            .h(theme::HISTORY_ROW)
            .px_3()
            .gap_2()
            .rounded(colors.radius)
            .cursor_pointer()
            .hover(|row| row.bg(colors.list_hover))
            .when(ix == self.chosen, |row| row.bg(colors.list_active))
            .child(
                Icon::new(IconName::SquareCode)
                    .flex_none()
                    .size(theme::SMALL_ICON)
                    .text_color(colors.muted_foreground),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(snippet.name.clone()),
            )
            .children(place.map(|place| {
                div()
                    .flex_none()
                    .max_w(theme::SNIPPET_PLACE)
                    .truncate()
                    .text_size(theme::SMALL_TEXT)
                    .text_color(colors.muted_foreground)
                    .child(place)
            }))
            .on_click(cx.listener(move |this, _, window, cx| {
                if this.may_go(Leave::Row(ix), cx) {
                    this.page = Page::Fill;
                    this.choose(ix, window, cx);
                }
            }))
            .into_any_element()
    }

    fn render_list(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let colors = cx.theme();
        let this = cx.entity();
        let pick = |shows_all: bool| {
            let this = this.clone();
            move |window: &mut Window, cx: &mut App| {
                this.update(cx, |this, cx| {
                    this.shows_all = shows_all;
                    this.look(window, cx);
                });
            }
        };
        let rows = self.found.iter().enumerate();
        let rows: Vec<_> = rows.map(|(ix, one)| self.render_row(ix, one, cx)).collect();
        v_flex()
            .flex_none()
            .w(theme::SNIPPETS_LIST)
            .h_full()
            .border_r_1()
            .border_color(colors.border)
            .child(
                v_flex()
                    .p_3()
                    .gap_2()
                    .child(
                        Input::new(&self.search)
                            .prefix(Icon::new(IconName::Search).size(theme::SMALL_ICON)),
                    )
                    .child(segments(
                        "which snippets",
                        [
                            Segment::new("For this place", !self.shows_all, pick(false)),
                            Segment::new("All snippets", self.shows_all, pick(true)),
                        ],
                    )),
            )
            .child(
                v_flex()
                    .id("list of snippets")
                    .flex_1()
                    .min_h_0()
                    .px_2()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .when(rows.is_empty(), |list| {
                        list.child(
                            div()
                                .p_3()
                                .text_color(colors.muted_foreground)
                                .child("Nothing like this"),
                        )
                    })
                    .children(rows),
            )
            .child(
                h_flex()
                    .p_2()
                    .gap_1()
                    .child(
                        controls::tool("new snippet")
                            .icon(IconName::Plus)
                            .label("New snippet")
                            .on_click(cx.listener(|this, _, window, cx| {
                                if this.may_go(Leave::New, cx) {
                                    this.edit(&Snippet::default(), window, cx);
                                }
                            })),
                    )
                    .child(div().flex_1())
                    .child(
                        controls::icon("import snippets")
                            .icon(IconName::Download)
                            .tooltip("Import from a file…")
                            .on_click(cx.listener(|_, _, window, cx| Self::import(window, cx))),
                    )
                    .child(
                        controls::icon("export snippets")
                            .icon(IconName::Upload)
                            .tooltip("Export all to a file…")
                            .on_click(cx.listener(|this, _, window, cx| this.export(window, cx))),
                    ),
            )
    }

    fn render_command(&self, cx: &Context<Self>) -> AnyElement {
        const PLAIN: &str = "letters, digits and _ - . / : @ % + , =";
        let colors = cx.theme();
        let pieces = match self.pieces(cx) {
            Ok(pieces) => pieces.into_iter(),
            Err(name) => {
                return div()
                    .id("no quotes here")
                    .test_support()
                    .text_sm()
                    .text_color(colors.danger)
                    .child(format!(
                        "In this command “{name}” takes only {PLAIN}: anything else could run as a \
                         command of its own. Move the field, or write $(…) instead of `…`."
                    ))
                    .into_any_element();
            }
        };
        // Every line on its own, and what was filled in in another colour.
        let mut lines: Vec<Vec<(String, bool)>> = vec![Vec::new()];
        for (text, is_value) in pieces {
            for (ix, part) in text.split('\n').enumerate() {
                if ix > 0 {
                    lines.push(Vec::new());
                }
                if let Some(line) = lines.last_mut() {
                    line.push((part.to_owned(), is_value));
                }
            }
        }
        let lines = lines.into_iter().map(|line| {
            let mut text = String::new();
            let mut marks = Vec::new();
            for (part, is_value) in line {
                let start = text.len();
                text.push_str(&part);
                if is_value && !part.is_empty() {
                    let style = gpui_kit::HighlightStyle {
                        color: Some(colors.link),
                        ..gpui_kit::HighlightStyle::default()
                    };
                    marks.push((start..text.len(), style));
                }
            }
            div().child(gpui_kit::StyledText::new(text).with_highlights(marks))
        });
        v_flex()
            .id("what will run")
            .test_support()
            .p_3()
            .max_h(theme::PASTE_HEIGHT)
            .overflow_y_scroll()
            .rounded(colors.radius)
            .border_1()
            .border_color(colors.border)
            .bg(colors.muted)
            .font_family(colors.mono_font_family.clone())
            .font_features(theme::plain_letters())
            .children(lines)
            .into_any_element()
    }

    fn render_fill(&self, snippet: &Snippet, cx: &Context<Self>) -> AnyElement {
        let colors = cx.theme();
        let open = self.open.iter().map(|one| {
            let id = SharedString::from(format!("snippet field {}", one.field.name));
            h_flex()
                .gap_3()
                .child(
                    div()
                        .flex_none()
                        .w(theme::SNIPPET_FIELD)
                        .truncate()
                        .text_color(colors.muted_foreground)
                        .child(one.field.name.clone()),
                )
                .child(
                    div()
                        .id(id)
                        .test_support()
                        .flex_1()
                        .child(Input::new(&one.input)),
                )
        });
        let open: Vec<_> = open.collect();
        let is_ready = self.view.is_some() && self.empty(cx).is_none() && self.pieces(cx).is_ok();
        let again = snippet.clone();
        let quiet = |text: SharedString| {
            div()
                .text_size(theme::SMALL_TEXT)
                .text_color(colors.muted_foreground)
                .child(text)
        };
        v_flex()
            .size_full()
            .gap_4()
            .child(
                h_flex()
                    .items_start()
                    .gap_1()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().font_semibold().truncate().child(snippet.name.clone()))
                            .when(!snippet.note.is_empty(), |head| {
                                head.child(quiet(snippet.note.clone().into()))
                            }),
                    )
                    .child(
                        controls::icon("edit snippet")
                            .icon(IconName::Pencil)
                            .tooltip("Change it")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.edit(&again, window, cx);
                            })),
                    )
                    .child(
                        controls::icon("delete snippet")
                            .icon(IconName::Trash)
                            .tooltip("Delete it")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.ask(Question::Delete, window, cx);
                            })),
                    ),
            )
            .when(!open.is_empty(), |page| {
                page.child(v_flex().gap_2().children(open))
            })
            .child(
                v_flex()
                    .gap_1p5()
                    .child(quiet("What will run".into()))
                    .child(self.render_command(cx)),
            )
            .child(div().flex_1())
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div().flex_1().children(
                            self.view
                                .is_none()
                                .then(|| quiet("Open a terminal to use it".into())),
                        ),
                    )
                    .child(
                        controls::action("insert snippet")
                            .label("Insert")
                            .disabled(!is_ready)
                            .tooltip("Type it, without running it")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.finish(false, window, cx);
                            })),
                    )
                    .child(
                        controls::main_action("run snippet")
                            .icon(IconName::Play)
                            .label(if snippet.asks { "Run…" } else { "Run" })
                            .disabled(!is_ready)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.finish(true, window, cx);
                            })),
                    ),
            )
            .into_any_element()
    }

    fn render_question(
        &self,
        question: Question,
        snippet: &Snippet,
        cx: &Context<Self>,
    ) -> AnyElement {
        let place = self.view.as_ref().and(self.here.as_ref());
        let place = place
            .map(|here| format!(" on {}", here.name))
            .unwrap_or_default();
        let (id, title, text) = match question {
            Question::Run => (
                "run it?",
                format!("Run “{}”{place}?", snippet.name),
                "You wanted to be asked before this one.",
            ),
            Question::Delete => (
                "delete it?",
                format!("Delete “{}”?", snippet.name),
                "It goes from this list. Nothing happens on a server.",
            ),
        };
        let yes = match question {
            Question::Run => Button::new("yes run").primary().label("Run"),
            Question::Delete => Button::new("yes delete snippet").danger().label("Delete"),
        };
        v_flex()
            .id(id)
            .test_support()
            .size_full()
            .gap_4()
            .child(div().font_semibold().child(title))
            .child(text)
            .child(self.render_command(cx))
            .child(div().flex_1())
            .child(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        controls::action("not this snippet")
                            .track_focus(&self.safe)
                            .label("Cancel")
                            .on_click(cx.listener(|this, _, window, cx| this.back(window, cx))),
                    )
                    .child(yes.h(theme::CONTROL_HEIGHT).on_click(cx.listener(
                        move |this, _, window, cx| match question {
                            Question::Run => this.send(true, window, cx),
                            Question::Delete => this.delete(window, cx),
                        },
                    ))),
            )
            .into_any_element()
    }

    fn render_form(&self, form: &Form, cx: &Context<Self>) -> AnyElement {
        let colors = cx.theme();
        let here = self.here.as_ref();
        let mut places = vec![Where::Everywhere];
        places.extend(here.and_then(|here| here.folder.clone()).map(Where::Folder));
        places.extend(here.map(|here| Where::Host(here.id)));
        if !places.contains(&form.place) {
            places.push(form.place.clone());
        }
        let this = cx.entity();
        let places = places.into_iter().map(|place| {
            let label = match &place {
                Where::Everywhere => "Everywhere".into(),
                Where::Folder(name) => SharedString::from(format!("In {name}")),
                Where::Host(_) => format!("On {}", self.name_of(&place, cx)).into(),
            };
            let (this, is_chosen) = (this.clone(), form.place == place);
            Segment::new(label, is_chosen, move |_, cx| {
                this.update(cx, |this, cx| {
                    if let Page::Edit(form) = &mut this.page {
                        form.place = place.clone();
                        cx.notify();
                    }
                });
            })
        });
        let places: Vec<_> = places.collect();
        let is_whole = !form.name.read(cx).value().trim().is_empty()
            && !form.command.read(cx).value().trim().is_empty();
        let field = |label: &'static str, id: &'static str, input: AnyElement| {
            v_flex()
                .gap_1()
                .child(div().text_color(colors.muted_foreground).child(label))
                .child(div().id(id).test_support().child(input))
        };
        v_flex()
            .size_full()
            .gap_3()
            .child(field(
                "Name",
                "snippet name",
                Input::new(&form.name).into_any_element(),
            ))
            .child(field(
                "Command",
                "snippet command",
                Textarea::new(&form.command)
                    .h(theme::SNIPPET_COMMAND)
                    .font_family(colors.mono_font_family.clone())
                    .into_any_element(),
            ))
            .child(
                div()
                    .text_size(theme::SMALL_TEXT)
                    .text_color(colors.muted_foreground)
                    .child("{{port}} asks for a value, {{port=80}} suggests one"),
            )
            .child(field(
                "Note",
                "snippet note",
                Input::new(&form.note).into_any_element(),
            ))
            .child(
                v_flex()
                    .gap_1()
                    .child(div().text_color(colors.muted_foreground).child("Seen"))
                    .child(segments("snippet place", places)),
            )
            .child(
                div().id("snippet asks").test_support().child(
                    Checkbox::new("asks before running")
                        .label("Ask before running")
                        .checked(form.asks)
                        .on_click(cx.listener(|this, is_on: &bool, _, cx| {
                            if let Page::Edit(form) = &mut this.page {
                                form.asks = *is_on;
                                cx.notify();
                            }
                        })),
                ),
            )
            .child(div().flex_1())
            .child(if form.leaving.is_some() {
                h_flex()
                    .id("unsaved snippet")
                    .test_support()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .text_color(colors.warning)
                            .child("Not saved yet"),
                    )
                    .child(
                        controls::action("throw away")
                            .danger()
                            .label("Discard")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.go(false, window, cx)),
                            ),
                    )
                    .child(
                        controls::action("go on editing")
                            .label("Keep editing")
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Page::Edit(form) = &mut this.page {
                                    form.leaving = None;
                                    cx.notify();
                                }
                            })),
                    )
                    .child(
                        controls::main_action("save first")
                            .label("Save")
                            .disabled(!is_whole)
                            .on_click(cx.listener(|this, _, window, cx| this.go(true, window, cx))),
                    )
                    .into_any_element()
            } else {
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        controls::action("not saved")
                            .label("Cancel")
                            .on_click(cx.listener(|this, _, window, cx| this.back(window, cx))),
                    )
                    .child(
                        controls::main_action("save snippet")
                            .label("Save")
                            .disabled(!is_whole)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.save(window, cx);
                            })),
                    )
                    .into_any_element()
            })
            .into_any_element()
    }
}

impl Form {
    fn written(&self, cx: &App) -> Snippet {
        Snippet {
            id: self.id,
            name: self.name.read(cx).value().trim().to_owned(),
            command: self.command.read(cx).value().trim().to_owned(),
            note: self.note.read(cx).value().trim().to_owned(),
            place: self.place.clone(),
            asks: self.asks,
        }
    }
}

fn read(path: &std::path::Path) -> Result<Vec<Snippet>, StoreError> {
    if fs::metadata(path)?.len() > LARGEST {
        return Err(io::Error::from(io::ErrorKind::FileTooLarge).into());
    }
    let bytes = fs::read(path)?;
    let text = String::from_utf8(bytes).map_err(|_| StoreError::Broken)?;
    import(&text)
}

impl Render for SnippetsWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme();
        let page = match (&self.page, self.snippet()) {
            (Page::Edit(form), _) => self.render_form(form, cx),
            (Page::Ask(question), Some(snippet)) => self.render_question(*question, snippet, cx),
            (Page::Fill, Some(snippet)) => self.render_fill(snippet, cx),
            (_, None) => div()
                .text_color(colors.muted_foreground)
                .child("Commands you use often. Fill in the fields and go.")
                .into_any_element(),
        };
        let key = |key: &'static str, what: &'static str| {
            h_flex()
                .gap_1p5()
                .child(div().text_color(colors.foreground).child(key))
                .child(what)
        };
        let is_editing = matches!(self.page, Page::Edit(_));
        v_flex()
            .id("snippets")
            .test_support()
            .w_full()
            .when(!is_editing, |window| {
                // The field would keep these keys to itself.
                window
                    .capture_action(cx.listener(|this, _: &MoveDown, window, cx| {
                        cx.stop_propagation();
                        this.choose(this.chosen + 1, window, cx);
                    }))
                    .capture_action(cx.listener(|this, _: &MoveUp, window, cx| {
                        cx.stop_propagation();
                        this.choose(this.chosen.saturating_sub(1), window, cx);
                    }))
            })
            .children(snippets::problem(cx).map(|problem| {
                h_flex()
                    .id("snippets problem")
                    .test_support()
                    .px_4()
                    .py_2()
                    .gap_2()
                    .border_b_1()
                    .border_color(colors.border)
                    .text_color(colors.warning)
                    .child(Icon::new(IconName::TriangleAlert).flex_none())
                    .child(problem)
            }))
            .child(
                h_flex()
                    .items_start()
                    .h(theme::SNIPPETS_HEIGHT)
                    .child(self.render_list(cx))
                    .child(div().flex_1().min_w_0().h_full().p_4().child(page)),
            )
            .child(
                h_flex()
                    .id("snippet keys")
                    .test_support()
                    .px_4()
                    .py_2()
                    .gap_4()
                    .border_t_1()
                    .border_color(colors.border)
                    .text_size(theme::SMALL_TEXT)
                    .text_color(colors.muted_foreground)
                    .when(!is_editing, |keys| {
                        keys.child(key("Enter", "Next field, then insert"))
                            .child(key("Ctrl+Enter", "Run"))
                    })
                    .child(key("Esc", "Close")),
            )
    }
}
