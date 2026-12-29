//! How to sign in, and what starts then.

use gpui_kit::{
    Context, Div, ParentElement as _, Styled as _,
    component::{button::Button, h_flex, input::Input, v_flex},
    prelude::FluentBuilder as _,
};

use super::{Choice, Field, Kind, SessionForm};

const CHOICES: [(Choice, &str); 4] = [
    (Choice::Any, "Automatic"),
    (Choice::Key, "Key"),
    (Choice::Password, "Password"),
    (Choice::Agent, "Agent"),
];

impl SessionForm {
    pub(super) fn render_ssh(&self, cx: &Context<Self>) -> Div {
        let ssh = &self.draft.options.ssh;
        let has_credential = self.names_user && self.credential.is_some();
        let compression = |this: &mut Self, is_on| this.draft.options.ssh.compression = is_on;
        let stays = |this: &mut Self, is_on| this.draft.options.ssh.stays_open = is_on;
        let files = |this: &mut Self, is_on| this.draft.options.ssh.shows_files = is_on;
        let follows = |this: &mut Self, is_on| this.draft.options.ssh.follows_folder = is_on;
        let is_ssh = self.kind == Kind::Ssh;
        v_flex()
            .gap_3()
            .map(|part| {
                if has_credential {
                    part.child(Self::faint("The credential tells how to sign in.", cx))
                } else {
                    part.child(self.render_way(cx))
                }
            })
            .when(is_ssh, |part| {
                part.child(self.field(
                    "command",
                    "Command to run",
                    None,
                    Input::new(&self.fields.command),
                    cx,
                ))
                .child(Self::tick(
                    "stays open",
                    "Open a shell when the command ends",
                    ssh.stays_open,
                    stays,
                    cx,
                ))
                .child(Self::tick(
                    "shows files",
                    "Show the files of the server",
                    ssh.shows_files,
                    files,
                    cx,
                ))
                .when(ssh.shows_files, |part| {
                    part.child(Self::tick(
                        "follows folder",
                        "Files follow the folder of the terminal, if the shell tells it",
                        ssh.follows_folder,
                        follows,
                        cx,
                    ))
                })
            })
            .child(Self::tick(
                "compression",
                "Compress what is sent, for slow networks",
                ssh.compression,
                compression,
                cx,
            ))
    }

    fn render_way(&self, cx: &Context<Self>) -> Div {
        let set = |this: &mut Self, choice| this.choice = choice;
        let said = match self.choice {
            Choice::Any => "RMote tries the agent and your usual keys, then asks for a password.",
            Choice::Agent => "RMote uses the keys that the agent of Windows already holds.",
            Choice::Key => "RMote asks for the passphrase when the server wants the key.",
            Choice::Password => "RMote uses the saved password, or asks when it connects.",
        };
        v_flex()
            .gap_2()
            .child(Self::choose("way", CHOICES, self.choice, set, cx))
            .when(self.choice == Choice::Key, |way| {
                let key = self.fields.key.clone();
                way.child(
                    h_flex()
                        .items_end()
                        .gap_2()
                        .child(self.field(
                            "key file",
                            "Private key",
                            Some(Field::Key),
                            Input::new(&self.fields.key),
                            cx,
                        ))
                        .child(Button::new("browse").label("Browse…").on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.browse(&key, "Choose a private key", window, cx);
                            },
                        ))),
                )
            })
            .child(Self::faint(said, cx))
    }
}
