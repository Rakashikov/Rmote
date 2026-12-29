//! How the server stands in the list and in its tab.

use gpui_kit::{
    Context, Div, ParentElement as _, Styled as _,
    component::{input::Input, v_flex},
};
use rmote_core::Color;

use super::SessionForm;

impl SessionForm {
    pub(super) fn render_bookmark(&self, cx: &Context<Self>) -> Div {
        let (fields, bookmark) = (&self.fields, &self.draft.options.bookmark);
        let workspace = self.workspace.upgrade();
        let library = workspace.map(|workspace| workspace.read(cx).library().clone());
        let folders = library.map_or_else(Vec::new, |library| {
            let folders = library.read(cx).hosts().folders().iter();
            folders.map(|folder| folder.name.clone()).collect()
        });
        let folders = Self::suggest("folders", "Folders", folders, &fields.folder);
        let colors = [
            (None, "Folder's"),
            (Some(Color::Amber), "Amber"),
            (Some(Color::Violet), "Violet"),
            (Some(Color::Blue), "Blue"),
            (Some(Color::Green), "Green"),
            (Some(Color::Rose), "Rose"),
            (Some(Color::Ice), "Ice"),
        ];
        let color = |this: &mut Self, color| this.draft.options.bookmark.color = color;
        let locks = |this: &mut Self, is_on| this.draft.options.bookmark.locks_title = is_on;
        let tells = |this: &mut Self, is_on| this.draft.options.bookmark.tells_of_loss = is_on;
        v_flex()
            .gap_3()
            .child(
                Self::row()
                    .child(self.field("name", "Name", None, Input::new(&fields.name), cx))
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
                    .child(Self::faint("Colour", cx))
                    .child(Self::choose("colour", colors, bookmark.color, color, cx)),
            )
            .child(self.field("note", "Note", None, Input::new(&fields.note), cx))
            .child(Self::tick(
                "locks title",
                "Do not show the titles that programs give the tab",
                bookmark.locks_title,
                locks,
                cx,
            ))
            .child(Self::tick(
                "tells of loss",
                "Tell me when the connection is lost while I am elsewhere",
                bookmark.tells_of_loss,
                tells,
                cx,
            ))
    }
}
