//! What is remembered for signing in, as the window sees it. The secrets themselves never come here.

use gpui_kit::{AsyncApp, Context, EventEmitter, SharedString, Task, WeakEntity};
use rmote_core::{Passwords, Vault, VaultError};

pub struct Keeper {
    vault: Vault,
    rules: Passwords,
    /// Why the list cannot be used.
    problem: Option<SharedString>,
}

/// It has been read, or changed.
pub struct Changed;

impl EventEmitter<Changed> for Keeper {}

impl Keeper {
    pub fn new(vault: Vault, cx: &mut Context<Self>) -> Self {
        let this = Self {
            vault,
            rules: Passwords::default(),
            problem: None,
        };
        this.look(cx);
        this
    }

    pub fn vault(&self) -> &Vault {
        &self.vault
    }

    pub fn rules(&self) -> &Passwords {
        &self.rules
    }

    pub fn problem(&self) -> Option<&SharedString> {
        self.problem.as_ref()
    }

    /// Reads the list again. Another window may have changed it.
    pub fn look(&self, cx: &Context<Self>) {
        self.work(Vault::rules, cx).detach();
    }

    /// Does something with the vault beside everything else, and reads the list afterwards.
    pub fn work<T: Send + 'static>(
        &self,
        act: impl FnOnce(&Vault) -> Result<T, VaultError> + Send + 'static,
        cx: &Context<Self>,
    ) -> Task<Result<T, VaultError>> {
        let vault = self.vault.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let working = cx.background_executor().spawn(async move {
                let done = act(&vault);
                (done, vault.rules())
            });
            let (done, rules) = working.await;
            let _ = this.update(cx, |this, cx| {
                match rules {
                    Ok(rules) => {
                        this.rules = rules;
                        this.problem = None;
                    }
                    Err(error) => this.problem = Some(format!("{error}.").into()),
                }
                cx.emit(Changed);
                cx.notify();
            });
            done
        })
    }
}
