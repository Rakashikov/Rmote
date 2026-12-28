//! Writes down a server, or changes one, and the small questions around the list.

use std::path::PathBuf;

use gpui_kit::{
    App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, PathPromptOptions, Render, SharedString, Styled as _, Subscription,
    TestSupportExt as _, WeakEntity, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Selectable as _, StyledExt as _, WindowExt as _,
        button::{Button, ButtonGroup},
        checkbox::Checkbox,
        h_flex,
        input::{Input, InputEvent, InputState},
        menu::{DropdownMenu as _, PopupMenuItem},
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
};
use rmote_core::{Address, AddressError, Change, Host, Secret, Way};

use crate::{controls, theme, workspace::Workspace};

/// Without the secret and the path, which have fields of their own.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Choice {
    Any,
    Key,
    Password,
    Agent,
}

impl Choice {
    const ALL: [(Self, &str); 4] = [
        (Self::Any, "Automatic"),
        (Self::Key, "Key"),
        (Self::Password, "Password"),
        (Self::Agent, "Agent"),
    ];
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Field {
    Host,
    Port,
    User,
    Key,
}

pub struct HostForm {
    workspace: WeakEntity<Workspace>,
    /// What is changed. `None` for a new one.
    before: Option<Host>,
    name: Entity<InputState>,
    folder: Entity<InputState>,
    host: Entity<InputState>,
    port: Entity<InputState>,
    user: Entity<InputState>,
    key: Entity<InputState>,
    password: Entity<InputState>,
    choice: Choice,
    remember: bool,
    wrong: Option<(Field, SharedString)>,
    _subscriptions: Vec<Subscription>,
}

/// `address` is already known when somebody has been there.
pub fn add(
    address: Option<Address>,
    workspace: &Entity<Workspace>,
    window: &mut Window,
    cx: &mut App,
) {
    open(None, address, workspace, window, cx);
}

pub fn edit(host: Host, workspace: &Entity<Workspace>, window: &mut Window, cx: &mut App) {
    let address = host.address.clone();
    open(Some(host), Some(address), workspace, window, cx);
}

fn open(
    before: Option<Host>,
    address: Option<Address>,
    workspace: &Entity<Workspace>,
    window: &mut Window,
    cx: &mut App,
) {
    let is_new = before.is_none();
    let form = cx.new(|cx| HostForm::new(before, address, workspace, window, cx));
    let first = form.read(cx).name.clone();
    let workspace = workspace.clone();
    window.open_alert_dialog(cx, move |dialog, _, _| {
        let (saved, left) = (form.clone(), workspace.clone());
        dialog
            .confirm()
            .width(theme::QUESTION_WIDTH)
            .title(if is_new {
                "New connection"
            } else {
                "Edit connection"
            })
            .ok_text(if is_new { "Save and connect" } else { "Save" })
            .cancel_text("Cancel")
            .child(form.clone())
            .on_ok(move |_, window, cx| saved.update(cx, |form, cx| form.save(window, cx)))
            .on_cancel(move |_, window, cx| {
                left.update(cx, |workspace, cx| workspace.focus_active(window, cx));
                true
            })
    });
    first.update(cx, |field, cx| field.focus(window, cx));
}

impl HostForm {
    fn new(
        before: Option<Host>,
        address: Option<Address>,
        workspace: &Entity<Workspace>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut field = |hint: &'static str, text: String| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(hint)
                    .default_value(text)
            })
        };
        let (choice, key) = match before.as_ref().map(|host| &host.way) {
            None | Some(Way::Any) => (Choice::Any, String::new()),
            Some(Way::Key(file)) => (Choice::Key, file.display().to_string()),
            Some(Way::Password) => (Choice::Password, String::new()),
            Some(Way::Agent) => (Choice::Agent, String::new()),
        };
        let (user, host, port) = match address {
            Some(Address { user, host, port }) => (user, host, port.to_string()),
            None => (None, String::new(), "22".to_owned()),
        };
        let folder = before.as_ref().and_then(|host| host.folder.clone());
        let name = before.as_ref().map(|host| host.name.clone());
        let name = field("web-01", name.unwrap_or_default());
        let folder = field("None", folder.unwrap_or_default());
        let host = field("10.0.4.11", host);
        let port = field("22", port);
        let user = field("As in Windows", user.unwrap_or_default());
        let key = field(r"C:\Users\me\.ssh\id_ed25519", key);
        let password = cx.new(|cx| InputState::new(window, cx).masked(true));
        let mut subscriptions =
            vec![
                cx.subscribe_in(&host, window, |this, _, event, window, cx| {
                    if matches!(event, InputEvent::Blur) {
                        this.take_apart(window, cx);
                    }
                }),
            ];
        for field in [&host, &port, &user, &key] {
            subscriptions.push(cx.subscribe(field, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) && this.wrong.take().is_some() {
                    cx.notify();
                }
            }));
        }
        Self {
            workspace: workspace.downgrade(),
            before,
            name,
            folder,
            host,
            port,
            user,
            key,
            password,
            choice,
            remember: false,
            wrong: None,
            _subscriptions: subscriptions,
        }
    }

    fn text(field: &Entity<InputState>, cx: &App) -> String {
        field.read(cx).value().trim().to_owned()
    }

    /// `me@web:2222` in the field of the host belongs into three.
    fn take_apart(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = Self::text(&self.host, cx);
        let Ok(address) = text.parse::<Address>() else {
            return;
        };
        if address.host == text {
            return;
        }
        let mut set = |field: &Entity<InputState>, text: String| {
            field.update(cx, |field, cx| field.set_value(text, window, cx));
        };
        if let Some(user) = address.user {
            set(&self.user, user);
        }
        if address.port != 22 {
            set(&self.port, address.port.to_string());
        }
        set(&self.host, address.host);
    }

    fn address(&self, cx: &App) -> Result<Address, (Field, SharedString)> {
        let host = Self::text(&self.host, cx);
        if host.is_empty() {
            return Err((Field::Host, "Enter a host".into()));
        }
        let place = host.parse::<Address>();
        let place = place.map_err(|error| (Field::Host, error.to_string().into()))?;
        let port = Self::text(&self.port, cx);
        let port = match &*port {
            "" => 22,
            port => port.parse().ok().filter(|port| *port != 0).ok_or_else(|| {
                (
                    Field::Port,
                    SharedString::from(AddressError::Port.to_string()),
                )
            })?,
        };
        let user = Self::text(&self.user, cx);
        if user.is_empty() {
            return Ok(Address { port, ..place });
        }
        // Read once more, so that nothing gets in that could not be written down.
        let address = Address {
            user: Some(user),
            port,
            ..place
        };
        let read = address.to_string().parse::<Address>();
        match read {
            Ok(read) if read == address => Ok(address),
            _ => Err((Field::User, AddressError::User.to_string().into())),
        }
    }

    fn way(&self, cx: &App) -> Result<Way, (Field, SharedString)> {
        Ok(match self.choice {
            Choice::Any => Way::Any,
            Choice::Password => Way::Password,
            Choice::Agent => Way::Agent,
            Choice::Key => {
                // Windows copies a path together with quotation marks.
                let key = Self::text(&self.key, cx);
                let key = key.trim_matches('"');
                if key.is_empty() {
                    return Err((Field::Key, "Choose the file of the key".into()));
                }
                Way::Key(PathBuf::from(key))
            }
        })
    }

    /// Whether the dialog may close.
    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.take_apart(window, cx);
        let read = self.address(cx).and_then(|address| {
            let way = self.way(cx)?;
            Ok((address, way))
        });
        let (address, way) = match read {
            Ok(read) => read,
            Err(wrong) => {
                self.wrong = Some(wrong);
                cx.notify();
                return false;
            }
        };
        let name = Self::text(&self.name, cx);
        let name = if name.is_empty() {
            address.host.clone()
        } else {
            name
        };
        let folder = Self::text(&self.folder, cx);
        let mut host = Host::new(name, address);
        if let Some(before) = &self.before {
            host.id = before.id;
        }
        host.folder = (!folder.is_empty()).then_some(folder);
        host.way = way;
        let password = self.password.read(cx).value().to_string();
        let first = (self.choice == Choice::Password && !password.is_empty())
            .then(|| (Secret::from(password), self.remember));
        self.password
            .update(cx, |field, cx| field.set_value("", window, cx));
        let before = self.before.take();
        let _ = self.workspace.update(cx, |workspace, cx| {
            workspace.library().clone().update(cx, |library, cx| {
                library.change(Change::Put(host.clone()), cx);
                if let Some(before) = &before
                    && before.address != host.address
                {
                    library.forget(&before.address, cx);
                }
            });
            if before.is_none() {
                workspace.connect_to(host.address.clone(), Some(host), first, window, cx);
            } else {
                workspace.focus_active(window, cx);
            }
        });
        true
    }

    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose a private key".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                let path = path.display().to_string();
                this.key
                    .update(cx, |field, cx| field.set_value(path, window, cx));
            });
        })
        .detach();
    }

    fn render_field(
        &self,
        id: &'static str,
        label: &'static str,
        field: Option<Field>,
        input: Input,
        cx: &App,
    ) -> gpui_kit::Div {
        let wrong = self.wrong.as_ref();
        let wrong = wrong.filter(|(wrong, _)| Some(*wrong) == field);
        v_flex()
            .flex_1()
            .min_w_0()
            .gap_1()
            .child(div().text_color(cx.theme().muted_foreground).child(label))
            .child(div().id(id).test_support().child(input))
            .children(wrong.map(|(_, text)| {
                div()
                    .id("wrong field")
                    .test_support()
                    .text_size(theme::SMALL_TEXT)
                    .text_color(cx.theme().danger)
                    .child(text.clone())
            }))
    }

    /// The folders that there are, beside the field for a new name.
    fn render_folders(&self, cx: &App) -> impl IntoElement + use<> {
        let workspace = self.workspace.upgrade();
        let library = workspace.map(|workspace| workspace.read(cx).library().clone());
        let folders = library.map_or_else(Vec::new, |library| {
            let folders = library.read(cx).hosts().folders().iter();
            folders.map(|folder| folder.name.clone()).collect()
        });
        let field = self.folder.clone();
        controls::icon("folders")
            .size(theme::SEGMENT_HEIGHT)
            .icon(IconName::ChevronDown)
            .tooltip("Folders")
            .dropdown_menu(move |menu, _, _| {
                folders.iter().fold(menu, |menu, name| {
                    let (field, chosen) = (field.clone(), name.clone());
                    menu.item(
                        PopupMenuItem::new(name.clone()).on_click(move |_, window, cx| {
                            let chosen = chosen.clone();
                            field.update(cx, |field, cx| field.set_value(chosen, window, cx));
                        }),
                    )
                })
            })
    }

    fn render_way(&self, cx: &Context<Self>) -> gpui_kit::Div {
        let faint = |text: &'static str| div().text_color(cx.theme().muted_foreground).child(text);
        let body = v_flex().gap_2();
        match self.choice {
            Choice::Any => body.child(faint(
                "RMote tries the agent and your usual keys, then asks for a password.",
            )),
            Choice::Agent => body.child(faint(
                "RMote uses the keys that the agent of Windows already holds.",
            )),
            Choice::Key => body
                .child(
                    h_flex()
                        .items_end()
                        .gap_2()
                        .child(self.render_field(
                            "key file",
                            "Private key",
                            Some(Field::Key),
                            Input::new(&self.key),
                            cx,
                        ))
                        .child(
                            Button::new("browse").label("Browse…").on_click(
                                cx.listener(|this, _, window, cx| this.browse(window, cx)),
                            ),
                        ),
                )
                .child(faint(
                    "RMote asks for the passphrase once and can keep it in Windows Credential \
                     Manager.",
                )),
            Choice::Password if self.before.is_some() => {
                body.child(faint("RMote asks for the password when it connects."))
            }
            Choice::Password => body
                .child(self.render_field(
                    "host password",
                    "Password",
                    None,
                    Input::new(&self.password).mask_toggle(),
                    cx,
                ))
                .child(
                    Checkbox::new("remember")
                        .label("Remember in Windows Credential Manager")
                        .checked(self.remember)
                        .on_click(cx.listener(|this, is_on, _, cx| {
                            this.remember = *is_on;
                            cx.notify();
                        })),
                )
                .child(faint("Leave it empty and RMote asks when it connects.")),
        }
    }
}

impl Render for HostForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let choices = Choice::ALL.map(|(choice, label)| {
            Button::new(label)
                .label(label)
                .flex_1()
                .selected(self.choice == choice)
        });
        let row = || h_flex().items_start().gap_3();
        let folders = self.render_folders(cx);
        v_flex()
            .gap_3()
            .text_sm()
            .child(
                row()
                    .child(self.render_field("name", "Name", None, Input::new(&self.name), cx))
                    .child(self.render_field(
                        "folder",
                        "Folder",
                        None,
                        Input::new(&self.folder).suffix(folders),
                        cx,
                    )),
            )
            .child(
                row()
                    .child(self.render_field(
                        "host",
                        "Host",
                        Some(Field::Host),
                        Input::new(&self.host),
                        cx,
                    ))
                    .child(
                        self.render_field(
                            "port",
                            "Port",
                            Some(Field::Port),
                            Input::new(&self.port),
                            cx,
                        )
                        .flex_none()
                        .w(theme::PORT_WIDTH),
                    ),
            )
            .child(self.render_field(
                "user",
                "User",
                Some(Field::User),
                Input::new(&self.user),
                cx,
            ))
            .child(
                v_flex()
                    .gap_1()
                    .child(div().font_medium().child("Sign in with"))
                    .child(ButtonGroup::new("way").w_full().children(choices).on_click(
                        cx.listener(|this, chosen: &Vec<usize>, _, cx| {
                            let chosen = chosen.first().and_then(|ix| Choice::ALL.get(*ix));
                            if let Some((choice, _)) = chosen {
                                this.choice = *choice;
                                this.wrong = None;
                                cx.notify();
                            }
                        }),
                    )),
            )
            .child(self.render_way(cx).when(true, |body| body.pt_1()))
    }
}

/// The password goes, too, so it is asked for once more.
pub fn delete(host: &Host, workspace: &Entity<Workspace>, window: &mut Window, cx: &mut App) {
    let (id, address) = (host.id, host.address.clone());
    let title = format!("Delete {}?", host.name);
    let workspace = workspace.clone();
    // The menu gives the keys back to where they were. Enter and Escape belong here now.
    let main = cx.focus_handle();
    let focus = main.clone();
    window.open_alert_dialog(cx, move |dialog, _, _| {
        let (yes, no, address) = (workspace.clone(), workspace.clone(), address.clone());
        dialog
            .confirm()
            .width(theme::QUESTION_WIDTH)
            .title(title.clone())
            .ok_text("Delete")
            .ok_variant(gpui_kit::component::button::ButtonVariant::Danger)
            .cancel_text("Cancel")
            .child(
                div()
                    .track_focus(&main)
                    .child("RMote forgets its password, too. Nothing changes on the server."),
            )
            .on_ok(move |_, window, cx| {
                yes.update(cx, |workspace, cx| {
                    workspace.library().clone().update(cx, |library, cx| {
                        library.change(Change::Remove(id), cx);
                        library.forget(&address, cx);
                    });
                    workspace.focus_active(window, cx);
                });
                true
            })
            .on_cancel(move |_, window, cx| {
                no.update(cx, |workspace, cx| workspace.focus_active(window, cx));
                true
            })
    });
    window.defer(cx, move |window, cx| focus.focus(window, cx));
}

pub fn rename_folder(
    name: SharedString,
    workspace: &Entity<Workspace>,
    window: &mut Window,
    cx: &mut App,
) {
    let field = cx.new(|cx| InputState::new(window, cx).default_value(name.clone()));
    let (first, workspace) = (field.clone(), workspace.clone());
    window.open_alert_dialog(cx, move |dialog, _, _| {
        let (yes, no) = (workspace.clone(), workspace.clone());
        let (field, before) = (field.clone(), name.clone());
        dialog
            .confirm()
            .width(theme::QUESTION_WIDTH)
            .title("Rename folder")
            .ok_text("Rename")
            .cancel_text("Cancel")
            .child(
                div()
                    .id("folder name")
                    .test_support()
                    .child(Input::new(&field)),
            )
            .on_ok(move |_, window, cx| {
                let now = field.read(cx).value().trim().to_owned();
                if now.is_empty() {
                    return false;
                }
                yes.update(cx, |workspace, cx| {
                    let change = Change::RenameFolder(before.to_string(), now);
                    let library = workspace.library().clone();
                    library.update(cx, |library, cx| library.change(change, cx));
                    workspace.focus_active(window, cx);
                });
                true
            })
            .on_cancel(move |_, window, cx| {
                no.update(cx, |workspace, cx| workspace.focus_active(window, cx));
                true
            })
    });
    first.update(cx, |field, cx| {
        field.focus(window, cx);
        field.select_all(window, cx);
    });
}
