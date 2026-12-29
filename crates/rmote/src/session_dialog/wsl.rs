//! A system of Linux on this computer.

use gpui_kit::{
    Context, Div, ParentElement as _, Styled as _,
    component::{input::Input, v_flex},
};
use rmote_core::Program;

use super::{Field, SessionForm};

impl SessionForm {
    pub(super) fn render_wsl(&self, cx: &Context<Self>) -> Div {
        let fields = &self.fields;
        let workspace = self.workspace.upgrade();
        let systems = workspace.map_or_else(Vec::new, |workspace| {
            let programs = workspace.read(cx).programs().iter();
            programs
                .filter(|program| program.is_wsl())
                .map(|program: &Program| program.name.clone())
                .collect()
        });
        let systems = Self::suggest("systems", "Installed systems", systems, &fields.system);
        v_flex()
            .gap_3()
            .child(
                Self::row()
                    .child(self.field(
                        "system",
                        "System",
                        Some(Field::Host),
                        Input::new(&fields.system).suffix(systems),
                        cx,
                    ))
                    .child(self.field(
                        "system user",
                        "User",
                        None,
                        Input::new(&fields.system_user),
                        cx,
                    )),
            )
            .child(self.field(
                "system folder",
                "Start in this folder",
                None,
                Input::new(&fields.system_folder),
                cx,
            ))
            .child(self.field(
                "system command",
                "Command to run",
                None,
                Input::new(&fields.system_command),
                cx,
            ))
    }
}
