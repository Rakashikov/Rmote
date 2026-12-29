//! How the server stands in the list and in its tab.

use gpui_kit::{
    Context, Div, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    Styled as _, TestSupportExt as _,
    assets::IconName,
    component::{
        ActiveTheme as _, Icon, StyledExt as _, button::Button, h_flex, input::Input, v_flex,
    },
    div,
    prelude::FluentBuilder as _,
};
use rmote_core::Color;

use super::SessionForm;
use crate::{
    controls::{self, Dot, dot},
    popup, theme,
};

const COLORS: [(Option<Color>, &str); 7] = [
    (None, "Like the folder"),
    (Some(Color::Amber), "Amber"),
    (Some(Color::Violet), "Violet"),
    (Some(Color::Blue), "Blue"),
    (Some(Color::Green), "Green"),
    (Some(Color::Rose), "Rose"),
    (Some(Color::Ice), "Ice"),
];

impl SessionForm {
    /// The colour that it has from its folder.
    fn folder_color(&self, cx: &Context<Self>) -> Option<Color> {
        let folder = Self::text(&self.fields.folder, cx);
        let workspace = self.workspace.upgrade()?;
        let library = workspace.read(cx).library().read(cx);
        let folder = library
            .hosts()
            .folders()
            .iter()
            .find(|one| one.name == folder)?;
        Some(folder.color)
    }

    pub(super) fn render_bookmark(&self, cx: &Context<Self>) -> Div {
        let (fields, bookmark) = (&self.fields, &self.draft.options.bookmark);
        let workspace = self.workspace.upgrade();
        let library = workspace.map(|workspace| workspace.read(cx).library().clone());
        let folders = library.map_or_else(Vec::new, |library| {
            let folders = library.read(cx).hosts().folders().iter();
            folders.map(|folder| folder.name.clone()).collect()
        });
        let folders = Self::suggest("folders", "Folders", folders, &fields.folder);
        let from_folder = self.folder_color(cx);
        let colors = COLORS.map(|(color, label)| {
            Button::new(label)
                .outline()
                .when(bookmark.color == color, |button| controls::lit(button, cx))
                .accessibility_label(label)
                .child(dot(theme::folder(color.or(from_folder)), Dot::Full))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.draft.options.bookmark.color = color;
                    cx.notify();
                }))
        });
        v_flex()
            .gap_3()
            .child(self.render_place(from_folder, cx))
            .child(
                Self::row()
                    .child(
                        self.field("name", "Name", None, Input::new(&fields.name), cx)
                            .child(Self::small("Empty: the address is the name", cx)),
                    )
                    .child(self.field(
                        "folder",
                        "Folder",
                        None,
                        Input::new(&fields.folder).suffix(folders),
                        cx,
                    )),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(Self::faint("Colour of its dot, line and tab", cx))
                    .child(h_flex().flex_wrap().gap_2().children(colors))
                    .child(Self::small(
                        "For example rose for live servers, so that nobody mistakes them",
                        cx,
                    )),
            )
            .child(
                self.field("note", "Note", None, Input::new(&fields.note), cx)
                    .child(Self::small("Shown when the mouse rests on the server", cx)),
            )
            .child(
                v_flex()
                    .child(Self::switch(
                        "tells of loss",
                        "Tell me when the connection is lost",
                        "A message inside RMote, also when another tab is in sight",
                        bookmark.tells_of_loss,
                        |this, is_on| this.draft.options.bookmark.tells_of_loss = is_on,
                        cx,
                    ))
                    .child(Self::switch(
                        "locks title",
                        "Keep the name in the tab",
                        "Programs on the server cannot change it",
                        bookmark.locks_title,
                        |this, is_on| this.draft.options.bookmark.locks_title = is_on,
                        cx,
                    )),
            )
    }

    /// The row as it will stand in the list.
    fn render_place(
        &self,
        from_folder: Option<Color>,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let colors = cx.theme();
        let color = self.draft.options.bookmark.color;
        let label = color.map_or_else(|| "usual".to_owned(), |color| format!("{color:?}"));
        let folder = Self::text(&self.fields.folder, cx);
        let there = self.name_there(cx);
        let name = Self::text(&self.fields.name, cx);
        let name = if name.is_empty() { there.clone() } else { name };
        let place = (name != there).then_some(there);
        v_flex()
            .gap_1()
            .child(Self::faint("This is how it looks in the list", cx))
            .child(
                popup::card(cx)
                    .when(!folder.is_empty(), |card| {
                        card.child(
                            h_flex()
                                .gap_2()
                                .font_semibold()
                                .text_color(colors.muted_foreground)
                                .child(Icon::new(IconName::ChevronDown))
                                .child(folder),
                        )
                    })
                    .child(
                        h_flex()
                            .id(SharedString::from(format!("picture {label}")))
                            .test_support()
                            .h(theme::CONTROL_HEIGHT)
                            .px_2()
                            .gap_2()
                            .rounded(theme::CHIP_RADIUS)
                            .bg(colors.list_active)
                            .child(dot(theme::folder(color.or(from_folder)), Dot::Full))
                            .child(div().flex_1().min_w_0().truncate().child(name))
                            .children(place.map(|place| Self::small(place, cx).truncate())),
                    ),
            )
    }
}
