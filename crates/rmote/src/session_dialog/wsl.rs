//! A system of Linux on this computer.

use gpui_kit::{
    Context, Div, IntoElement as _, ParentElement as _, SharedString, Styled as _,
    assets::IconName,
    component::{h_flex, input::Input, v_flex},
    prelude::FluentBuilder as _,
};

use super::{Field, SessionForm};
use crate::{controls, popup};

impl SessionForm {
    pub(super) fn render_wsl(&self, cx: &Context<Self>) -> Div {
        let fields = &self.fields;
        let chosen = Self::text(&fields.system, cx);
        let workspace = self.workspace.upgrade();
        let found = workspace.map_or_else(Vec::new, |workspace| {
            let programs = workspace.read(cx).programs().iter();
            let systems = programs.filter(|program| program.is_wsl());
            systems.map(|program| program.name.clone()).collect()
        });
        let wrong = self.wrong.as_ref();
        let wrong = wrong.filter(|(field, _)| *field == Field::Host);
        let systems = if found.is_empty() {
            // Windows has not answered yet, or there are none.
            self.field(
                "system",
                "Which system",
                Some(Field::Host),
                Input::new(&fields.system),
                cx,
            )
        } else {
            let is_gone = !chosen.is_empty() && !found.contains(&chosen);
            let gone = is_gone.then(|| (chosen.clone(), "Not found on this computer"));
            let cards = std::iter::once((String::new(), "What Windows starts by itself"))
                .chain(found.into_iter().map(|name| (name, "On this computer")))
                .chain(gone)
                .map(|(name, hint)| {
                    let label: SharedString = if name.is_empty() {
                        "The usual one".into()
                    } else {
                        name.clone().into()
                    };
                    let id = SharedString::from(format!("system {name}"));
                    popup::choice(id, IconName::HardDrive, label, hint, cx)
                        .when(name == chosen, |button| controls::lit(button, cx))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            Self::write(&this.fields.system, name.clone(), window, cx);
                            this.wrong = None;
                            cx.notify();
                        }))
                        .into_any_element()
                });
            v_flex()
                .gap_1()
                .child(Self::faint("Which system", cx))
                .child(Self::cards(cards))
                .children(wrong.map(|wrong| Self::complaint(wrong, cx)))
        };
        v_flex().gap_3().child(systems).child(
            h_flex()
                .items_start()
                .gap_3()
                .child(self.field(
                    "system user",
                    "User",
                    None,
                    Input::new(&fields.system_user),
                    cx,
                ))
                .child(
                    self.field(
                        "system folder",
                        "Start in",
                        None,
                        Input::new(&fields.system_folder),
                        cx,
                    )
                    .child(Self::small("~ is the home folder", cx)),
                )
                .child(self.field(
                    "system command",
                    "Run at the start",
                    None,
                    Input::new(&fields.system_command),
                    cx,
                )),
        )
    }
}
