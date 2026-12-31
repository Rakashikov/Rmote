//! What stands around the list.

use super::*;

/// The servers whose user does not want root until RMote is started again.
#[derive(Default)]
pub(super) struct Declined(HashSet<u64>);

impl gpui_kit::Global for Declined {}

impl FilePanel {
    /// `None` when that goes without saying.
    pub(super) fn render_secrecy(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        self.connection.read(cx).ftp()?;
        let colors = cx.theme();
        let (id, icon, color, text) = if self.is_secret()? {
            ("encrypted", IconName::Lock, colors.success, "Encrypted")
        } else {
            let (icon, text) = (IconName::LockOpen, "Not encrypted");
            ("not encrypted", icon, colors.warning, text)
        };
        Some(
            h_flex()
                .id(id)
                .test_support()
                .flex_none()
                .gap_1()
                .text_size(theme::SMALL_TEXT)
                .text_color(color)
                .child(Icon::new(icon).size(theme::SMALL_ICON))
                .child(text),
        )
    }

    /// The user is root already, or there is nobody to ask.
    pub(super) fn needs_no_root(&self, cx: &App) -> bool {
        let connection = self.connection.read(cx);
        !connection.works() || connection.user_name() == "root"
    }

    pub(super) fn render_shield(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        if self.needs_no_root(cx) {
            return None;
        }
        let is_raised = self.connection.read(cx).is_raised();
        let is_raising = self.connection.read(cx).is_raising();
        let button = controls::icon("root rights").loading(is_raising);
        Some(if is_raised {
            button
                .icon(IconName::ShieldOff)
                .tooltip("Back to your own rights")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.connection.update(cx, |it, cx| it.lower(None, cx));
                }))
        } else {
            button
                .icon(IconName::Shield)
                .tooltip("Work with the files as root")
                .on_click(cx.listener(|_, _, _, cx| cx.emit(RootWish::Raise)))
        })
    }

    /// Once for every server that the user has in the list.
    pub(super) fn render_root_offer(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let connection = self.connection.read(cx);
        let host = connection.host()?;
        let is_declined = cx.try_global::<Declined>();
        let is_declined = is_declined.is_some_and(|all| all.0.contains(&host));
        let is_wanted = connection.options().offers_root && !is_declined;
        if !is_wanted || connection.is_raised() || self.files.is_none() || self.needs_no_root(cx) {
            return None;
        }
        let colors = cx.theme();
        let offer = v_flex()
            .id("root offer")
            .test_support()
            .flex_none()
            .px_3()
            .py_2()
            .gap_2()
            .border_b_1()
            .border_color(colors.border)
            .bg(colors.warning.opacity(theme::ROOT_GROUND))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Icon::new(IconName::Shield)
                            .flex_none()
                            .text_color(colors.warning),
                    )
                    .child(div().min_w_0().child("Work with files as root?")),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_1()
                    .child(
                        controls::action("never root")
                            .ghost()
                            .label("Never for this server")
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(RootWish::Never))),
                    )
                    .child(
                        controls::action("no root now")
                            .ghost()
                            .label("Not now")
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.default_global::<Declined>().0.insert(host);
                                cx.notify();
                            })),
                    )
                    .child(
                        controls::action("raise rights")
                            .label("Raise rights…")
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(RootWish::Raise))),
                    ),
            );
        Some(offer.into_any_element())
    }

    pub(super) fn render_path(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let colors = cx.theme();
        let is_raised = self.connection.read(cx).is_raised();
        let root = is_raised.then(|| {
            h_flex()
                .id("as root")
                .test_support()
                .flex_none()
                .px_2()
                .rounded(theme::CHIP_RADIUS)
                .border_1()
                .border_color(colors.warning.opacity(0.4))
                .bg(colors.warning.opacity(theme::ROOT_GROUND))
                .text_size(theme::SMALL_TEXT)
                .text_color(colors.warning)
                .child("root")
        });
        h_flex()
            .key_context(FILE_PATH)
            .flex_none()
            .h(theme::SIDEBAR_HEADER)
            .pl_1p5()
            .pr_2()
            .gap_1()
            .border_b_1()
            .border_color(cx.theme().border)
            .when(is_raised, |path| {
                path.bg(colors.warning.opacity(theme::ROOT_GROUND))
            })
            .children(root)
            .child(
                controls::icon("up")
                    .icon(IconName::ArrowUp)
                    .tooltip("Up one folder (Backspace)")
                    .on_click(cx.listener(|this, _, window, cx| this.go_up(window, cx))),
            )
            .child(
                div()
                    .id("path")
                    .test_support()
                    .flex_1()
                    .min_w_0()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_size(theme::SMALL_TEXT)
                    .child(
                        Input::new(&self.field)
                            .aria_label("Folder on the server")
                            .bordered(false)
                            .h(theme::SIDEBAR_FIELD),
                    ),
            )
            .children(self.render_secrecy(cx))
            .children(self.render_shield(cx))
            .child(self.render_buttons(cx))
    }

    /// What there is, or what is picked of it.
    pub fn foot(&self) -> String {
        let all = |item: &Item| (item.opens(), item.size);
        if self.picking.is_empty() {
            return file_kind::sum(self.items.iter().map(all));
        }
        let picked = file_kind::sum(self.picked().into_iter().map(all));
        format!("{picked} picked")
    }

    pub(super) fn render_foot(&self, cx: &App) -> Option<AnyElement> {
        let hidden = self.all.len() - self.items.len();
        let hidden = (hidden > 0).then(|| format!("{hidden} hidden"));
        let free = self.disk.map(|(free, _)| format!("{} free", bytes(free)));
        let told = Some(self.foot()).filter(|told| !told.is_empty());
        let told: Vec<_> = [told, hidden, free].into_iter().flatten().collect();
        let is_empty = told.is_empty() || self.path.is_none();
        (!is_empty).then(|| controls::foot("files foot", told.join(", "), cx))
    }

    /// Instead of a list.
    pub(super) fn render_note(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let (id, text) = if self.is_unsupported {
            ("no files", "This server does not offer files.")
        } else if !self.items.is_empty() || self.complaint.is_some() {
            return None;
        } else if self.reading.is_some() {
            return Some(div().id("reading files").test_support().into_any_element());
        } else if self.path.is_some() {
            if self.all.is_empty() {
                ("empty folder", "This folder is empty.")
            } else {
                ("empty folder", "Only hidden files are in this folder.")
            }
        } else {
            return None;
        };
        let note = div().id(id).test_support().p_3().child(text);
        let note = note.text_color(cx.theme().muted_foreground);
        Some(note.into_any_element())
    }
}
