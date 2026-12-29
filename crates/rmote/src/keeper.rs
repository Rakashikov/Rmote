//! What is remembered for signing in, as the window sees it. The secrets themselves never come here.

use std::time::{Duration, Instant};

use gpui_kit::{AsyncApp, Context, EventEmitter, SharedString, Task, WeakEntity};
use rmote_core::{AskMaster, Passwords, Vault, VaultError};

/// Between two looks whether somebody is still there.
const LOOKS: Duration = Duration::from_secs(10);

pub struct Keeper {
    vault: Vault,
    rules: Passwords,
    /// Why the list cannot be used.
    problem: Option<SharedString>,
    touched: Instant,
    _watching: Task<()>,
}

/// It has been read, or changed.
pub struct Changed;

impl EventEmitter<Changed> for Keeper {}

impl Keeper {
    pub fn new(vault: Vault, cx: &mut Context<Self>) -> Self {
        let watching = cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            loop {
                cx.background_executor().timer(LOOKS).await;
                if this.update(cx, |this, cx| this.lock_when_idle(cx)).is_err() {
                    return;
                }
            }
        });
        let this = Self {
            vault,
            rules: Passwords::default(),
            problem: None,
            touched: cx.background_executor().now(),
            _watching: watching,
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

    /// Somebody uses the window.
    pub fn touch(&mut self, cx: &Context<Self>) {
        self.touched = cx.background_executor().now();
    }

    fn lock_when_idle(&self, cx: &Context<Self>) {
        let idle = cx.background_executor().now() - self.touched;
        if let AskMaster::AfterIdle(minutes) = self.rules.ask_master
            && idle >= Duration::from_secs(u64::from(minutes) * 60)
        {
            self.vault.lock();
        }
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
