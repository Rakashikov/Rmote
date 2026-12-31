//! Files with the rights of root.

use super::*;

impl Workspace {
    /// The files of this server become those of root.
    pub(super) fn raise_rights(
        &mut self,
        connection: &Entity<Connection>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if connection.read(cx).ftp().is_some() {
            raise_dialog::over_ssh(connection, &cx.entity(), window, cx);
            return;
        }
        let (of, view) = (connection.clone(), cx.entity().downgrade());
        let attempt = move |raised, cx: &mut App| {
            let raising = of.update(cx, |it, cx| it.raise(raised, cx));
            let (view, of) = (view.clone(), of.clone());
            cx.spawn(async move |cx| {
                raising.await?;
                // The button above the files is enough from now on.
                let _ = view.update(cx, |this, cx| this.never_offer_root(&of, cx));
                Ok(())
            })
        };
        let why = "You can see and change every file on the server, through sudo. The terminal \
                   stays as it is.";
        raise_dialog::raise(connection, why, std::rc::Rc::new(attempt), window, cx);
    }

    /// Whoever came over SSH only for that is asked for nothing more, if the password fits.
    pub(super) fn raise_when_wanted(
        &mut self,
        connection: &Entity<Connection>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_time =
            connection.update(cx, |it, _| it.works() && std::mem::take(&mut it.wants_root));
        if is_time {
            self.raise_rights(connection, window, cx);
        }
    }

    pub(super) fn never_offer_root(
        &mut self,
        connection: &Entity<Connection>,
        cx: &mut Context<Self>,
    ) {
        let id = connection.read(cx).host();
        let host = id.and_then(|id| self.library.read(cx).hosts().host(id));
        if let Some(mut host) = host.filter(|host| host.options.ssh.offers_root).cloned() {
            host.options.ssh.offers_root = false;
            self.library
                .update(cx, |library, cx| library.change(Change::Put(host), cx));
        }
    }

    /// The same machine, as somebody who signs in over SSH. The files are those of root there.
    pub(crate) fn open_as_root(
        &mut self,
        name: &str,
        address: Address,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut host = Host::new(format!("{name} as root"), address);
        host.what = What::Sftp;
        self.open_new(host, window, cx);
        if let Some(connection) = self.connection(cx).cloned() {
            connection.update(cx, |it, _| it.wants_root = true);
        }
    }
}
