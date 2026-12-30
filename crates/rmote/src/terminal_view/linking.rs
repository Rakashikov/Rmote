//! Opens addresses and paths that stand in the text. A path is a link only after the server has
//! said that it is there.

use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use gpui_kit::{
    App, ClipboardItem, Context, DismissEvent, Entity, EventEmitter, Focusable as _,
    InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Point, SharedString,
    Styled as _, Subscription, Task, TestSupportExt as _, Window, anchored,
    component::{
        ActiveTheme as _, StyledExt as _,
        menu::{PopupMenu, PopupMenuItem},
    },
    deferred, div,
};
use rmote_core::{Files, RemotePath};
use rmote_terminal::{Link, Spot, Target};

use super::TerminalView;
use crate::{
    settings::{self, LinkClick},
    terminal::Source,
    theme,
};

/// A mouse that only passes by asks nothing.
const REST: Duration = Duration::from_millis(150);
/// Files come and go.
const KNOWN: Duration = Duration::from_secs(30);

/// What to do with a path of the server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reveal {
    Show,
    Edit,
    Download,
}

pub(crate) struct OpenPath {
    pub path: RemotePath,
    pub is_folder: bool,
    pub act: Reveal,
}

impl EventEmitter<OpenPath> for TerminalView {}

/// Where it really is.
#[derive(Clone)]
struct There {
    path: RemotePath,
    is_folder: bool,
}

#[derive(Default)]
pub(super) struct Linking {
    /// Where the mouse is.
    spot: Option<Spot>,
    /// What stands there, whether it is there or not.
    under: Option<Link>,
    /// The button went down on it.
    pressed: Option<Target>,
    known: HashMap<Vec<u8>, (Instant, Option<There>)>,
    asking: Option<(Vec<u8>, Task<()>)>,
    /// Shall be shown as soon as the server has answered.
    wanted: Option<Vec<u8>>,
    /// Its menu is wanted here instead, and whether it can be opened now.
    wanted_menu: Option<(Point<Pixels>, bool)>,
    files: Option<(usize, Files)>,
    menu: Option<(Point<Pixels>, Entity<PopupMenu>, Subscription)>,
    holds_control: bool,
}

/// How the server is asked for it. `None` when nobody knows in which folder it is.
fn key(link: &Link) -> Option<Vec<u8>> {
    let Target::Path { path, .. } = &link.target else {
        return None;
    };
    if path.starts_with(b"/") || path.starts_with(b"~/") {
        return Some(path.clone());
    }
    let folder = RemotePath::new(link.folder.clone()?);
    Some(folder.join(path).as_bytes().to_vec())
}

/// Without `~`, dots and links on the way, but a link itself stays what it is.
async fn find(files: Files, key: Vec<u8>) -> Option<There> {
    let mut path = key.strip_prefix(b"~/").unwrap_or(&key);
    while let [shorter @ .., b'/'] = path {
        path = shorter;
    }
    let mut parts = path.split(|byte| *byte == b'/');
    let has_dots = parts.any(|part| matches!(part, b"." | b".."));
    let path = if path.starts_with(b"/") && !has_dots {
        RemotePath::new(path)
    } else {
        let end = path.iter().rposition(|byte| *byte == b'/');
        let (folder, name) = match end {
            Some(0) => (&b"/"[..], &path[1..]),
            Some(end) => (&path[..end], &path[end + 1..]),
            None => (&b"."[..], path),
        };
        if matches!(name, b"." | b".." | b"") {
            let whole = if path.is_empty() { b"." } else { path };
            files.find(&RemotePath::new(whole)).await.ok()?
        } else {
            let folder = files.find(&RemotePath::new(folder)).await.ok()?;
            folder.join(name)
        }
    };
    let is_folder = files.is_folder(&path).await.ok()?;
    Some(There { path, is_folder })
}

impl TerminalView {
    /// What can be opened under the mouse.
    pub(crate) fn link(&self) -> Option<&Link> {
        let link = self.linking.under.as_ref()?;
        (matches!(link.target, Target::Web(_)) || self.there(link).is_some()).then_some(link)
    }

    fn there(&self, link: &Link) -> Option<&There> {
        let (_, there) = self.linking.known.get(&key(link)?)?;
        there.as_ref()
    }

    /// Whether a click would open something now.
    fn may_open(&self, cx: &App) -> bool {
        self.linking.holds_control || settings::get(cx).opens_links == LinkClick::Plain
    }

    /// The one that is underlined.
    pub(crate) fn lit_link(&self, cx: &App) -> Option<&Link> {
        self.link().filter(|_| self.may_open(cx))
    }

    /// Whether a click here opens something.
    pub(super) fn is_on_link(&self, cx: &Context<Self>) -> bool {
        self.lit_link(cx).is_some()
    }

    pub(super) fn hold_control(&mut self, is_held: bool, cx: &mut Context<Self>) {
        if self.linking.holds_control != is_held {
            self.linking.holds_control = is_held;
            self.look_under(cx);
            cx.notify();
        }
    }

    pub(super) fn point_at(&mut self, spot: Option<Spot>, cx: &mut Context<Self>) {
        self.linking.spot = spot;
        if self.look_under(cx) {
            cx.notify();
        }
    }

    /// Also when other text has come under the mouse. Says whether it is something else now.
    pub(super) fn look_under(&mut self, cx: &mut Context<Self>) -> bool {
        let terminal = self.terminal.read(cx);
        let is_remote = matches!(terminal.source(), Source::Server(_));
        let spot = self.linking.spot;
        let under = spot.and_then(|spot| terminal.link_at(spot)).filter(|link| {
            is_remote && key(link).is_some() || matches!(link.target, Target::Web(_))
        });
        let has_changed = self.linking.under != under;
        if has_changed {
            let known = &mut self.linking.known;
            known.retain(|_, (since, _)| since.elapsed() < KNOWN);
        }
        // Nobody is asked about what the mouse only passes.
        let key = under.as_ref().filter(|_| self.may_open(cx)).and_then(key);
        self.linking.under = under;
        match key {
            Some(key) if !self.linking.known.contains_key(&key) => self.ask(key, REST, cx),
            // Whoever clicked waits for the answer.
            _ if self.linking.wanted.is_none() => self.linking.asking = None,
            _ => {}
        }
        has_changed
    }

    fn ask(&mut self, key: Vec<u8>, after: Duration, cx: &mut Context<Self>) {
        let is_asked = |asking: &(Vec<u8>, Task<()>)| asking.0 == key;
        let waits = self
            .linking
            .wanted
            .as_ref()
            .is_some_and(|wanted| *wanted != key);
        if waits || !after.is_zero() && self.linking.asking.as_ref().is_some_and(is_asked) {
            return;
        }
        let Source::Server(connection) = self.terminal.read(cx).source() else {
            return;
        };
        let connection = connection.clone();
        let asked = key.clone();
        let asking = cx.spawn(async move |this, cx| {
            if !after.is_zero() {
                cx.background_executor().timer(after).await;
            }
            let round = connection.read_with(cx, |connection, _| connection.round());
            let known = this.read_with(cx, |this, _| this.linking.files.clone());
            let known = known.ok().flatten().filter(|(of, _)| *of == round);
            let files = match known {
                Some((_, files)) => Some(files),
                None => {
                    let opening = connection.read_with(cx, |connection, _| connection.files());
                    opening.await.ok()
                }
            };
            let there = match files.clone() {
                Some(files) => find(files, key.clone()).await,
                None => None,
            };
            let _ = this.update(cx, |this, cx| {
                let linking = &mut this.linking;
                linking.files = files.map(|files| (round, files));
                linking
                    .known
                    .insert(key.clone(), (Instant::now(), there.clone()));
                linking.asking = None;
                if linking.wanted.take_if(|wanted| *wanted == key).is_some()
                    && let Some(there) = there
                {
                    if let Some((_, is_ready)) = &mut linking.wanted_menu {
                        *is_ready = true;
                    } else {
                        cx.emit(there.with(Reveal::Show));
                    }
                } else if linking.wanted.is_none() {
                    linking.wanted_menu = None;
                }
                cx.notify();
            });
        });
        self.linking.asking = Some((asked, asking));
    }

    /// Whether the press was for a link, and for nobody else.
    pub(super) fn press_link(&mut self, spot: Spot, cx: &mut Context<Self>) -> bool {
        self.point_at(Some(spot), cx);
        self.linking.pressed = self.linking.under.as_ref().and_then(|link| {
            // The server has not said yet, so it may be one.
            let is_open = key(link).is_some_and(|key| !self.linking.known.contains_key(&key));
            (is_open || self.link().is_some()).then(|| link.target.clone())
        });
        self.linking.pressed.is_some()
    }

    pub(super) fn forget_press(&mut self) {
        self.linking.pressed = None;
    }

    /// The button went up again.
    pub(super) fn open_pressed(&mut self, spot: Spot, cx: &mut Context<Self>) {
        let Some(pressed) = self.linking.pressed.take() else {
            return;
        };
        self.point_at(Some(spot), cx);
        let Some(link) = self
            .linking
            .under
            .clone()
            .filter(|link| link.target == pressed)
        else {
            return;
        };
        if let Target::Web(address) = &link.target {
            cx.open_url(address);
        } else if let Some(there) = self.there(&link) {
            cx.emit(there.with(Reveal::Show));
        } else if let Some(key) = key(&link) {
            self.linking.wanted_menu = None;
            self.linking.wanted = Some(key.clone());
            self.ask(key, Duration::ZERO, cx);
        }
    }

    pub(super) fn open_link_menu(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.forget_press();
        self.linking.wanted_menu = None;
        let Some(link) = self.link().cloned() else {
            let key = self.linking.under.as_ref().and_then(key);
            let is_open = |key: &Vec<u8>| !self.linking.known.contains_key(key);
            if let Some(key) = key.filter(is_open) {
                self.linking.wanted = Some(key.clone());
                self.linking.wanted_menu = Some((position, false));
                self.ask(key, Duration::ZERO, cx);
            }
            return;
        };
        let there = self.there(&link).cloned();
        let view = cx.entity();
        let item =
            |label: String, act: fn(&mut Self, &Link, &There, &mut Window, &mut Context<Self>)| {
                let (view, link, there) = (view.clone(), link.clone(), there.clone());
                PopupMenuItem::new(label).on_click(move |_, window, cx| {
                    if let Some(there) = &there {
                        view.update(cx, |this, cx| act(this, &link, there, window, cx));
                    }
                })
            };
        let menu = PopupMenu::build(window, cx, |menu, _, _| match (&link.target, &there) {
            (Target::Web(address), _) => {
                let (open, copy) = (address.clone(), address.clone());
                menu.item(
                    PopupMenuItem::new("Open in Browser")
                        .on_click(move |_, _, cx| cx.open_url(&open)),
                )
                .item(
                    PopupMenuItem::new("Copy Address").on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                    }),
                )
            }
            (Target::Path { line, .. }, Some(there)) => {
                let mut menu = menu.item(item("Show in Files".to_owned(), |_, _, there, _, cx| {
                    cx.emit(there.with(Reveal::Show));
                }));
                if !there.is_folder {
                    // The editor of Windows takes no line, so the menu tells it.
                    let line = line
                        .map(|line| format!(" (line {line})"))
                        .unwrap_or_default();
                    menu = menu.item(item(format!("Edit{line}"), |_, _, there, _, cx| {
                        cx.emit(there.with(Reveal::Edit));
                    }));
                }
                let go = if there.is_folder {
                    "Go There (cd)"
                } else {
                    "Go to Its Folder (cd)"
                };
                menu.item(item("Download".to_owned(), |_, _, there, _, cx| {
                    cx.emit(there.with(Reveal::Download));
                }))
                .separator()
                .item(item("Copy Full Path".to_owned(), |_, _, there, _, cx| {
                    let path = String::from_utf8_lossy(there.path.as_bytes()).into_owned();
                    cx.write_to_clipboard(ClipboardItem::new_string(path));
                }))
                .item(item(go.to_owned(), |this, _, there, window, cx| {
                    let folder = if there.is_folder {
                        Some(there.path.clone())
                    } else {
                        there.path.parent()
                    };
                    if let Some(command) = folder.and_then(|folder| folder.command_to_go()) {
                        this.insert(&command, false, window, cx);
                    }
                }))
            }
            (Target::Path { .. }, None) => menu,
        });
        let closing = cx.subscribe_in(&menu, window, |this, _, _: &DismissEvent, window, cx| {
            this.linking.menu = None;
            this.focus.focus(window, cx);
            cx.notify();
        });
        menu.focus_handle(cx).focus(window, cx);
        self.linking.menu = Some((position, menu, closing));
        cx.notify();
    }

    /// The server has answered for a click that waited.
    pub(super) fn open_wanted_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((position, _)) = self.linking.wanted_menu.take_if(|(_, is_ready)| *is_ready) {
            cx.defer_in(window, move |this, window, cx| {
                this.open_link_menu(position, window, cx);
            });
        }
    }

    pub(super) fn render_link_menu(&self) -> Option<impl IntoElement + use<>> {
        let (position, menu, _) = self.linking.menu.as_ref()?;
        let menu = anchored()
            .position(*position)
            .snap_to_window()
            .child(menu.clone());
        Some(deferred(menu).with_priority(1))
    }

    /// The text says one thing and the address may be another, so one shall see it before.
    pub(super) fn render_link_address(
        &self,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let link = self.link().filter(|link| link.is_hidden)?;
        let Target::Web(address) = &link.target else {
            return None;
        };
        let (first, _) = link.cells.first()?;
        let (last, columns) = link.cells.last()?;
        let cell = self.pen.as_ref()?.cell;
        let size = self.terminal.read(cx).size();
        let colors = cx.theme();
        // Below it, and above it at the end of the terminal.
        let row = if last + 1 < size.lines {
            f32::from(*last) + 1.
        } else {
            f32::from(*first) - 1.
        };
        let width = cell.width * f32::from(size.columns);
        let left = (cell.width * f32::from(columns.start))
            .min(width - theme::LINK_HINT)
            .max(Pixels::ZERO);
        let (server, address) = (server_of(address), address.clone());
        let hint = div()
            .id("link address")
            .test_support()
            .absolute()
            .top(theme::TERMINAL_TOP + cell.height * row)
            .left(theme::TERMINAL_EDGE + left)
            .max_w(theme::LINK_HINT.min(width))
            .flex()
            .gap_2()
            .px_2()
            .rounded(theme::CHIP_RADIUS)
            .border_1()
            .border_color(colors.border)
            .bg(colors.popover)
            .text_size(theme::SMALL_TEXT)
            .text_color(colors.popover_foreground)
            .child(div().flex_none().font_medium().child(server))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(colors.muted_foreground)
                    .child(SharedString::from(address)),
            );
        Some(hint)
    }

    /// The server is another one now, or a new session.
    pub(super) fn forget_links(&mut self) {
        self.linking = Linking::default();
    }
}

/// Where an address leads. What stands before an `@` only looks like it. Of a long name the end counts.
fn server_of(address: &str) -> String {
    const LONGEST: usize = 40;
    let rest = address.split_once("://").map_or(address, |(_, rest)| rest);
    let server = rest.split(['/', '?', '#', '\\']).next().unwrap_or(rest);
    let server = server.rsplit('@').next().unwrap_or(server);
    let length = server.chars().count();
    if length <= LONGEST {
        return server.to_owned();
    }
    let end: String = server.chars().skip(length - LONGEST).collect();
    format!("…{end}")
}

impl There {
    fn with(&self, act: Reveal) -> OpenPath {
        OpenPath {
            path: self.path.clone(),
            is_folder: self.is_folder,
            act,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::server_of;

    #[test]
    fn the_server_is_the_one_that_is_asked() {
        for (address, server) in [
            ("https://a.io/x", "a.io"),
            ("https://google.com:443@evil.io/", "evil.io"),
            ("https://a@b@evil.io:8080?q=@a.io", "evil.io:8080"),
            ("https://evil.io\\@a.io/", "evil.io"),
            ("http://evil.io#@a.io", "evil.io"),
        ] {
            assert_eq!(server_of(address), server, "{address}");
        }
        let long = format!("https://google.com.{}.evil.io/x", "a".repeat(60));
        let server = server_of(&long);
        assert!(server.starts_with('…') && server.ends_with(".evil.io"));
    }
}
