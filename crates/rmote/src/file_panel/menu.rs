//! What can be done with the files that are picked.

use gpui_kit::{Action, Global};
use rmote_core::Address;

use super::*;
use crate::{
    actions::{DownloadFiles, FileCopy, FileCut, FileEdit, FilePaste, FileProperties},
    properties,
};

/// Cut or copied files wait here for a folder. Only on their own server.
struct Clip {
    server: Address,
    paths: Vec<RemotePath>,
    is_cut: bool,
}

impl Global for Clip {}

impl FilePanel {
    fn clip<'a>(&self, cx: &'a App) -> Option<&'a Clip> {
        let clip = cx.try_global::<Clip>()?;
        let is_here = clip.server == *self.connection.read(cx).address();
        Some(clip).filter(|clip| is_here && !clip.paths.is_empty())
    }

    pub(super) fn is_cut(&self, name: &[u8], cx: &App) -> bool {
        let clip = self.clip(cx).filter(|clip| clip.is_cut);
        clip.zip(self.path.as_ref())
            .is_some_and(|(clip, path)| clip.paths.contains(&path.join(name)))
    }

    /// Whether the server copies and packs by itself, and has a shell.
    fn has_programs(&self) -> bool {
        self.files.as_ref().is_none_or(Files::has_programs)
    }

    pub(super) fn keep_picked(&self, is_cut: bool, cx: &mut Context<Self>) {
        // Nothing could be done with it later.
        if !is_cut && !self.has_programs() {
            return;
        }
        let paths = self.picked_paths();
        if !paths.is_empty() {
            let server = self.connection.read(cx).address().clone();
            cx.set_global(Clip {
                server,
                paths,
                is_cut,
            });
            cx.notify();
        }
    }

    pub(super) fn paste(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(files), Some(folder)) = (self.files.clone(), self.path.clone()) else {
            return;
        };
        let Some((paths, is_cut)) = self.clip(cx).map(|clip| (clip.paths.clone(), clip.is_cut))
        else {
            return;
        };
        if is_cut {
            // They are somewhere else then.
            let _ = cx.remove_global::<Clip>();
            let change = files.move_to(paths, &folder);
            self.change("Moving…", change, None, window, cx);
        } else {
            let change = files.copy(paths, &folder);
            self.change("Copying…", change, None, window, cx);
        }
    }

    pub(super) fn duplicate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let (Some(files), Some(folder)) = (&self.files, &self.path) {
            let change = files.copy(self.picked_paths(), folder);
            self.change("Copying…", change, None, window, cx);
        }
    }

    fn ask_where_to(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(folder) = &self.path else { return };
        let paths = self.picked_paths();
        let before = folder.to_string();
        let then =
            move |this: &mut Self, to: String, window: &mut Window, cx: &mut Context<Self>| {
                if let Some(files) = this.files.clone() {
                    let paths = paths.clone();
                    let change = async move {
                        let folder = files.find(&RemotePath::new(to)).await?;
                        files.move_to(paths, &folder).await
                    };
                    this.change("Moving…", change, None, window, cx);
                }
            };
        file_questions::folder(&before, &cx.entity(), then, window, cx);
    }

    fn pack(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let names = self.picked().iter().map(|item| item.name.clone()).collect();
        if let (Some(files), Some(folder)) = (&self.files, &self.path) {
            let packing = files.pack(folder, names);
            let change = async move { packing.await.map(drop) };
            self.change("Packing…", change, None, window, cx);
        }
    }

    pub(crate) fn make_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(folder) = self.path.clone() else {
            return;
        };
        let then =
            move |this: &mut Self, name: String, window: &mut Window, cx: &mut Context<Self>| {
                if let Some(files) = &this.files {
                    let change = files.make_file(&folder.join(name.as_bytes()));
                    this.change("Making a file…", change, Some(name.into()), window, cx);
                }
            };
        file_questions::name("New file", "Create", "", &cx.entity(), then, window, cx);
    }

    /// The folder that is picked, or the one in sight.
    fn open_shell(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let picked = match self.picked()[..] {
            [item] if item.opens() => self.picked_paths().pop(),
            _ => None,
        };
        if let Some(folder) = picked.or_else(|| self.path.clone()) {
            cx.emit(OpenShell(folder));
        }
    }

    pub(super) fn properties(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(folder), Some(files)) = (&self.path, &self.files) else {
            return;
        };
        let picked = self.picked().into_iter();
        let picked: Vec<_> = picked
            .map(|item| (folder.join(&item.name), item.clone()))
            .collect();
        if !picked.is_empty() {
            let user = self.connection.read(cx).user().map(str::to_owned);
            properties::show(picked, user, files, &cx.entity(), window, cx);
        }
    }

    pub(crate) fn set_mode(
        &mut self,
        path: &RemotePath,
        mode: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(files) = &self.files {
            let change = files.set_mode(path, mode);
            self.change("Changing the rights…", change, None, window, cx);
        }
    }

    pub(super) fn menu(&self, menu: PopupMenu, view: &Entity<Self>, cx: &App) -> PopupMenu {
        type Act = fn(&mut FilePanel, &mut Window, &mut Context<FilePanel>);
        let item = |label: &'static str, act: Act| {
            let view = view.clone();
            PopupMenuItem::new(label)
                .on_click(move |_, window, cx| view.update(cx, |this, cx| act(this, window, cx)))
        };
        // With its keys at the right.
        let known = |label: &'static str, icon: IconName, action: Box<dyn Action>, act: Act| {
            item(label, act).icon(icon).action(action)
        };
        let picked = self.picked();
        let count = picked.len();
        let is_one = count == 1;
        let is_file = is_one && !picked[0].opens();
        let copies = self.has_programs();
        let menu = menu
            .when(is_one, |menu| {
                menu.item(known(
                    "Open",
                    IconName::ExternalLink,
                    Box::new(FileEnter),
                    Self::enter_picked,
                ))
            })
            .when(is_file, |menu| {
                menu.item(known(
                    "Edit Here, Save Back to the Server",
                    IconName::Pencil,
                    Box::new(FileEdit),
                    |this, window, cx| this.open_picked(How::Edit, window, cx),
                ))
                .item(item("Open With…", |this, window, cx| {
                    this.open_picked(How::Choose, window, cx);
                }))
            })
            .when(is_one, PopupMenu::separator)
            .when(count > 0, |menu| {
                menu.item(known(
                    "Download",
                    IconName::Download,
                    Box::new(DownloadFiles),
                    |this, window, cx| this.download(false, window, cx),
                ))
                .item(item("Download To…", |this, window, cx| {
                    this.download(true, window, cx);
                }))
            });
        let menu = menu
            .item(
                item("Upload Files…", |this, window, cx| {
                    this.choose_uploads(false, window, cx);
                })
                .icon(IconName::Upload),
            )
            .item(item("Upload Folder…", |this, window, cx| {
                this.choose_uploads(true, window, cx);
            }))
            .separator()
            .when(count > 0, |menu| {
                menu.item(known(
                    "Cut",
                    IconName::Scissors,
                    Box::new(FileCut),
                    |this, _, cx| {
                        this.keep_picked(true, cx);
                    },
                ))
            })
            .when(count > 0 && copies, |menu| {
                menu.item(known(
                    "Copy",
                    IconName::Copy,
                    Box::new(FileCopy),
                    |this, _, cx| {
                        this.keep_picked(false, cx);
                    },
                ))
            })
            .item(
                known(
                    "Paste",
                    IconName::ClipboardPaste,
                    Box::new(FilePaste),
                    Self::paste,
                )
                .disabled(self.clip(cx).is_none()),
            )
            .when(count > 0, |menu| {
                menu.when(copies, |menu| {
                    menu.item(item("Make a Copy", Self::duplicate).icon(IconName::CopyPlus))
                })
                .item(item("Move To…", Self::ask_where_to).icon(IconName::FolderInput))
            })
            .separator();
        let menu = menu
            .when(is_one, |menu| {
                menu.item(item("Rename…", Self::rename).action(Box::new(FileRename)))
            })
            .item(item("New File…", Self::make_file).icon(IconName::FilePlus))
            .item(item("New Folder…", Self::make_folder).icon(IconName::FolderPlus))
            .separator()
            .item(item("Copy Path", |this, _, cx| this.copy_path(cx)))
            .when(copies, |menu| {
                menu.item(
                    item(
                        if is_one && !is_file {
                            "Open in a New Terminal"
                        } else {
                            "Open This Folder in a New Terminal"
                        },
                        Self::open_shell,
                    )
                    .icon(IconName::SquareTerminal),
                )
            })
            .when(count > 0 && copies, |menu| {
                menu.item(item("Pack Into an Archive", Self::pack).icon(IconName::FileArchive))
            })
            .item(item("Refresh", Self::refresh).action(Box::new(FileRefresh)));
        menu.when(count > 0, PopupMenu::separator)
            .when(count > 0, |menu| {
                menu.item(known(
                    "Rights and Properties…",
                    IconName::Shield,
                    Box::new(FileProperties),
                    Self::properties,
                ))
            })
            .when(count > 0, |menu| {
                menu.item(
                    known(
                        "Delete…",
                        IconName::Trash,
                        Box::new(FileDelete),
                        Self::ask_to_delete,
                    )
                    .danger(),
                )
            })
    }

    /// What the keys ask for.
    pub(super) fn listen<E: gpui_kit::InteractiveElement>(&self, list: E, cx: &Context<Self>) -> E {
        list.on_action(cx.listener(|this, _: &FileEdit, window, cx| {
            this.open_picked(How::Edit, window, cx);
        }))
        .on_action(cx.listener(|this, _: &FileCut, _, cx| this.keep_picked(true, cx)))
        .on_action(cx.listener(|this, _: &FileCopy, _, cx| this.keep_picked(false, cx)))
        .on_action(cx.listener(|this, _: &FilePaste, window, cx| this.paste(window, cx)))
        .on_action(cx.listener(|this, _: &FileProperties, window, cx| {
            this.properties(window, cx);
        }))
    }
}
