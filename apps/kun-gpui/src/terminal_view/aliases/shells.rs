//! Alias ownership belongs to one shell, not to an account or a PTY.
use super::syntax::{Transition, prompt_user};
use super::*;
use crate::i18n::tr;

const SWITCH_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_DEPTH: usize = 32;
const MANUAL: &str = "未确认新 Shell，请在空闲提示符下点击「应用到当前会话」";

#[derive(Default)]
pub(super) struct ShellState {
    pub(super) account: Option<String>,
    pub(super) applied: Vec<String>,
    pub(super) conflicts: Vec<String>,
    // Only a confirmed write acknowledges a revision. A fresh shell has none.
    pub(super) revision: Option<u64>,
    pub(super) unconfirmed: bool,
    // A built-in switch supplies the matching exit marker of this shell.
    nonce: Option<String>,
}

pub(super) struct Deferred {
    typing: bool,
    settle: Option<Task<()>>,
}

#[derive(Default)]
pub(in crate::terminal_view) struct Shells {
    pub(super) definitions: Vec<CommandAlias>,
    pub(super) revision: u64,
    pub(super) current: ShellState,
    parents: Vec<ShellState>,
    pub(super) pending: Option<Pending>,
    pub(super) deferred: Option<Deferred>,
}

pub(super) struct Pending {
    change: Transition,
    from: Option<String>,
    nonce: Option<String>,
    pub(super) automatic: bool,
    cancelled: bool,
    typing: bool,
    settle: Option<Task<()>>,
    _timeout: Task<()>,
}

enum Outcome {
    Entered,
    Returned,
    Unchanged,
    Unknown,
}

impl Shells {
    // All entry points resolve the same four outcomes. A prompt alone never
    // authorizes a switch: require a submitted command or a verified nonce.
    fn resolve(&mut self, pending: Pending, account: Option<String>) -> Outcome {
        let verified = pending.nonce.is_some();
        let same_user = account.is_some() && account == pending.from;
        match pending.change {
            Transition::Enter(target) => {
                if !verified && same_user && account.as_ref() != Some(&target) {
                    return Outcome::Unchanged;
                }
                if pending.cancelled
                    || account.as_ref().is_some_and(|user| user != &target)
                    || (!verified && (account.is_none() || same_user))
                {
                    return Outcome::Unknown;
                }
                if self.parents.len() == MAX_DEPTH {
                    self.parents.remove(0);
                }
                let child = ShellState {
                    account: Some(target),
                    nonce: pending.nonce,
                    ..Default::default()
                };
                let mut parent = std::mem::replace(&mut self.current, child);
                parent.account = pending.from.or(parent.account);
                self.parents.push(parent);
                Outcome::Entered
            }
            Transition::Leave => {
                if pending.cancelled {
                    return if !verified && same_user {
                        Outcome::Unchanged
                    } else {
                        Outcome::Unknown
                    };
                }
                let Some(parent) = self.parents.pop_if(|parent| {
                    verified || (account.is_some() && !same_user && parent.account == account)
                }) else {
                    return Outcome::Unknown;
                };
                self.current = parent;
                Outcome::Returned
            }
            Transition::Uncertain => Outcome::Unknown,
        }
    }

    pub(super) fn waiting(&self) -> bool {
        self.pending.is_some()
    }

    pub(super) fn typing(&self) -> bool {
        self.pending.as_ref().is_some_and(|p| p.typing)
            || self.deferred.as_ref().is_some_and(|d| d.typing)
    }
}

impl TerminalView {
    pub(in crate::terminal_view) fn alias_prompt_user(&self) -> Option<String> {
        if self.integration_at_prompt()
            && let Some(user) = self.reported_user()
        {
            return Some(user.to_owned());
        }
        self.prompt_at_cursor()
            .as_deref()
            .and_then(prompt_user)
            .map(str::to_owned)
    }

    // A changed account can revoke ownership even when the submitted command
    // could not be reconstructed, e.g. after cursor edits.
    pub(in crate::terminal_view) fn alias_owner_changed(&self, account: &str) -> bool {
        self.alias_shells
            .current
            .account
            .as_deref()
            .is_some_and(|owner| owner != account)
            && !self.alias_shells.waiting()
            && self.command_run.is_none()
            && self.alias_inject.is_none()
            && self.capture.is_none()
    }

    pub(in crate::terminal_view) fn begin_alias_change(
        &mut self,
        change: Transition,
        from: Option<String>,
        nonce: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let shells = &mut self.alias_shells;
        shells.deferred = None;
        if self.shell != "posix"
            || (shells.definitions.is_empty()
                && shells.current.applied.is_empty()
                && shells.current.conflicts.is_empty()
                && shells.parents.is_empty())
        {
            return;
        }
        let timer = cx.background_executor().timer(SWITCH_TIMEOUT);
        shells.pending = Some(Pending {
            change,
            from,
            nonce,
            automatic: auto_apply_aliases(cx),
            cancelled: false,
            typing: false,
            settle: None,
            _timeout: cx.spawn(async move |this, cx| {
                timer.await;
                let _ = this.update(cx, |view, cx| view.unknown_alias_shell(cx));
            }),
        });
        self.alias_feedback = None;
        cx.emit(AliasStateChanged);
    }

    pub(in crate::terminal_view) fn alias_switch_exited(
        &mut self,
        nonce: String,
        cx: &mut Context<Self>,
    ) {
        let shells = &mut self.alias_shells;
        if shells.pending.as_ref().is_some_and(|p| {
            matches!(p.change, Transition::Enter(_)) && p.nonce.as_ref() == Some(&nonce)
        }) {
            // The child exited before its first stable prompt.
            shells.pending = None;
            cx.emit(AliasStateChanged);
        } else if shells.current.nonce.as_ref() == Some(&nonce) {
            self.begin_alias_change(Transition::Leave, None, Some(nonce), cx);
        }
    }

    pub(in crate::terminal_view) fn alias_switch_input(
        &mut self,
        data: &[u8],
        cx: &mut Context<Self>,
    ) {
        if data == b"\x04" && !self.alias_shells.parents.is_empty() && self.alias_prompt_ready() {
            self.begin_alias_change(Transition::Leave, self.alias_prompt_user(), None, cx);
            return;
        }
        let Some(pending) = &mut self.alias_shells.pending else {
            if let Some(deferred) = &mut self.alias_shells.deferred {
                let finished_line = data == b"\x03"
                    || data == b"\x04"
                    || matches!(data.last(), Some(b'\r' | b'\n'));
                deferred.typing = !finished_line;
                deferred.settle = None;
            }
            return;
        };
        // Track only whether a line is outstanding. Never collect a password.
        pending.typing = !matches!(data.last(), Some(b'\r' | b'\n'));
        if data == b"\x03" {
            if pending.nonce.is_some() {
                self.cancel_alias_shell(cx);
            } else {
                // User aborted the switch (e.g. Ctrl+C at Password:). Suppress
                // automatic injection and manual-apply warnings, while letting
                // the returning prompt confirm if we stayed in the same shell.
                pending.settle = None;
                pending.automatic = false;
                pending.cancelled = true;
                pending.typing = false;
            }
        } else if pending.settle.take().is_some() && pending.typing {
            // Yield before the user's text is echoed, but keep automatic sync
            // deferred until the next idle prompt.
            self.finish_shell_change(cx);
        }
    }

    pub(in crate::terminal_view) fn observe_shell_change(&mut self, cx: &mut Context<Self>) {
        if self.engine.is_alt_screen() {
            self.unknown_alias_shell(cx);
            return;
        }
        let ready = self.alias_prompt_ready() && self.alias_inject.is_none();
        let Some(pending) = &mut self.alias_shells.pending else {
            return;
        };
        // Each output chunk restarts the quiet period, including split prompts.
        pending.settle = ready.then(|| {
            let timer = cx.background_executor().timer(SETTLE);
            cx.spawn(async move |this, cx| {
                timer.await;
                let _ = this.update(cx, |view, cx| view.finish_shell_change(cx));
            })
        });
    }

    pub(in crate::terminal_view) fn unknown_alias_shell(&mut self, cx: &mut Context<Self>) {
        if let Some(pending) = self.alias_shells.pending.take() {
            self.invalidate_alias_owner(pending.automatic, cx);
        }
    }

    pub(in crate::terminal_view) fn cancel_alias_shell(&mut self, cx: &mut Context<Self>) {
        if self.alias_shells.pending.take().is_some() {
            self.invalidate_alias_owner(false, cx);
        }
    }

    pub(in crate::terminal_view) fn invalidate_alias_owner(
        &mut self,
        notify: bool,
        cx: &mut Context<Self>,
    ) {
        self.alias_shells.current = ShellState {
            nonce: self.alias_shells.current.nonce.take(),
            unconfirmed: true,
            ..Default::default()
        };
        self.pending_alias_sync = false;
        self.alias_shells.deferred = None;
        cx.emit(AliasStateChanged);
        if notify && auto_apply_aliases(cx) && !self.alias_shells.definitions.is_empty() {
            self.show_alias_feedback(tr(MANUAL).to_owned(), false, cx);
        }
    }

    pub(in crate::terminal_view) fn observe_deferred_alias_sync(&mut self, cx: &mut Context<Self>) {
        if !auto_apply_aliases(cx)
            || self.alias_shells.current.unconfirmed
            || self.alias_shells.current.revision == Some(self.alias_shells.revision)
        {
            self.alias_shells.deferred = None;
            return;
        }
        if self.engine.is_alt_screen() {
            if let Some(deferred) = &mut self.alias_shells.deferred {
                deferred.settle = None;
            }
            return;
        }
        let ready = self.alias_prompt_ready() && self.alias_inject.is_none();
        let Some(deferred) = &mut self.alias_shells.deferred else {
            return;
        };
        let ready = ready && !deferred.typing;
        deferred.settle = ready.then(|| {
            let timer = cx.background_executor().timer(SETTLE);
            cx.spawn(async move |this, cx| {
                timer.await;
                let _ = this.update(cx, |view, cx| view.flush_deferred_alias_sync(cx));
            })
        });
    }

    fn flush_deferred_alias_sync(&mut self, cx: &mut Context<Self>) {
        let Some(deferred) = &mut self.alias_shells.deferred else {
            return;
        };
        deferred.settle = None;
        if deferred.typing || !self.alias_prompt_ready() || self.alias_inject.is_some() {
            return;
        }
        self.alias_shells.deferred = None;
        if auto_apply_aliases(cx)
            && !self.alias_shells.current.unconfirmed
            && self.alias_shells.current.revision != Some(self.alias_shells.revision)
        {
            self.reconcile_aliases(true, cx);
        }
    }

    pub(in crate::terminal_view) fn clear_pending_shell_settle(&mut self) {
        if let Some(pending) = &mut self.alias_shells.pending {
            pending.settle = None;
        }
        if let Some(deferred) = &mut self.alias_shells.deferred {
            deferred.settle = None;
        }
    }

    fn finish_shell_change(&mut self, cx: &mut Context<Self>) {
        if let Some(pending) = &mut self.alias_shells.pending {
            pending.settle = None;
        }
        if !self.alias_prompt_ready() || self.alias_inject.is_some() {
            return;
        }
        let Some(pending) = self.alias_shells.pending.take() else {
            return;
        };
        let automatic = pending.automatic && auto_apply_aliases(cx);
        let typing = pending.typing;
        let apply = automatic && !typing;
        let account = self.alias_prompt_user();
        match self.alias_shells.resolve(pending, account) {
            Outcome::Unknown => return self.invalidate_alias_owner(automatic, cx),
            Outcome::Unchanged => {
                if apply {
                    self.try_flush_alias_sync(cx);
                }
            }
            Outcome::Entered | Outcome::Returned => {
                self.pending_alias_sync = false;
                let shells = &self.alias_shells;
                let needs_sync = !shells.current.unconfirmed
                    && shells.current.revision != Some(shells.revision);
                if needs_sync && apply {
                    self.reconcile_aliases(true, cx);
                } else if needs_sync && automatic && typing {
                    self.alias_shells.deferred = Some(Deferred {
                        typing: true,
                        settle: None,
                    });
                }
            }
        }
        cx.emit(AliasStateChanged);
    }
}
