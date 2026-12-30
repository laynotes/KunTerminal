//! Command alias injection into the active shell.
//!
//! Lines are written directly to the PTY transport and never go through
//! history tracking or bracketed paste, so they produce no command block.
//! New sessions get an initial guarded script; later config edits are
//! reconciled into already-open shells as soon as they are idle at a prompt.
mod shells;
pub(super) mod syntax;
pub(super) use shells::Shells;
use std::time::{Duration, Instant};

use gpui_kit::{AnyElement, Context, EventEmitter, Task, div, prelude::*, px, relative};
use kun_core::alias_echo::{AliasEcho, DONE_FALLBACK};
use kun_proto::{AliasInjection, CommandAlias, CustomCommand};
use kun_terminal::TerminalEngine;

use super::{KunTheme, TerminalSessionStatus, TerminalView};
use crate::persistence::auto_apply_aliases;

/// Emitted when injected aliases or conflicts for this session change.
pub(crate) struct AliasStateChanged;
impl EventEmitter<AliasStateChanged> for TerminalView {}

const SETTLE: Duration = Duration::from_millis(250);
const TIMEOUT: Duration = Duration::from_secs(8);
const FEEDBACK: Duration = Duration::from_secs(3);

pub(crate) enum AfterInject {
    Login(CustomCommand),
    Directory,
}

pub(super) struct AliasInject {
    after: Option<AfterInject>,
    revision: u64,
    phase: Phase,
    _timeout: Task<()>,
}

enum Phase {
    Waiting {
        script: AliasInjection,
        deadline: Instant,
        settle: Option<Task<()>>,
    },
    Sent {
        names: Vec<String>,
        conflicts: Vec<String>,
        echo: Box<AliasEcho>,
        silent: bool,
    },
}

pub(super) struct AliasFeedback {
    text: String,
    success: bool,
    _timer: Task<()>,
}

fn applied_message(count: usize) -> String {
    if crate::i18n::english() {
        format!(
            "Applied {count} command alias{} for this session",
            if count == 1 { "" } else { "es" }
        )
    } else {
        format!("已应用 {count} 条命令别名（仅当前会话）")
    }
}

impl TerminalView {
    pub(crate) fn shell_family(&self) -> &str {
        &self.shell
    }

    /// Only edit or remove definitions that belong to this shell.
    pub(crate) fn applied_alias_names(&self) -> &[String] {
        let shells = &self.alias_shells;
        if shells.waiting()
            || shells
                .current
                .account
                .as_ref()
                .is_some_and(|owner| self.alias_prompt_user().is_some_and(|user| user != *owner))
        {
            &[]
        } else {
            &shells.current.applied
        }
    }

    pub(crate) fn alias_conflicts(&self) -> &[String] {
        &self.alias_shells.current.conflicts
    }

    pub(super) fn hide_alias_echo(&mut self, bytes: &[u8]) -> Option<Vec<u8>> {
        let Phase::Sent {
            echo,
            names,
            conflicts,
            ..
        } = &mut self.alias_inject.as_mut()?.phase
        else {
            return None;
        };
        let output = echo.feed(bytes);
        // A timeout may occur between a conflict marker and the next prompt.
        for name in echo.drain_conflicts() {
            if names.contains(&name) && !conflicts.contains(&name) {
                conflicts.push(name);
            }
        }
        Some(output)
    }

    fn alias_timer(delay: Duration, cx: &mut Context<Self>) -> Task<()> {
        let timer = cx.background_executor().timer(delay);
        cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |view, cx| view.finish_alias_inject(cx));
        })
    }

    /// Cache only the current shell's enabled commands. Updating the cache
    /// alone (including on replay) must never schedule a PTY write.
    pub(crate) fn set_alias_definitions(&mut self, aliases: &[CommandAlias]) {
        self.alias_shells.definitions = aliases
            .iter()
            .filter(|a| a.enabled && a.shells.contains(&self.shell))
            .cloned()
            .collect();
    }

    pub(crate) fn start_session_aliases(
        &mut self,
        aliases: &[CommandAlias],
        after: Option<AfterInject>,
        cx: &mut Context<Self>,
    ) {
        self.set_alias_definitions(aliases);
        if let Some(script) = kun_proto::alias_injection(aliases, &self.shell) {
            self.start_alias_injection(script, after, cx);
        } else {
            self.continue_after_alias(after, cx);
        }
    }

    /// Login commands and directory changes follow the initial script.
    pub(crate) fn start_alias_injection(
        &mut self,
        script: AliasInjection,
        after: Option<AfterInject>,
        cx: &mut Context<Self>,
    ) {
        self.alias_inject = None;
        if !auto_apply_aliases(cx) || script.line.is_empty() || script.count == 0 {
            self.continue_after_alias(after, cx);
            return;
        }
        self.alias_inject = Some(AliasInject {
            after,
            revision: self.alias_shells.revision,
            phase: Phase::Waiting {
                script,
                deadline: Instant::now() + TIMEOUT,
                settle: None,
            },
            _timeout: Self::alias_timer(TIMEOUT, cx),
        });
    }

    /// The workspace calls this for changes to enabled definitions. Each
    /// suspended shell compares its own last confirmed revision on return.
    pub(crate) fn sync_aliases(&mut self, aliases: &[CommandAlias], cx: &mut Context<Self>) {
        self.set_alias_definitions(aliases);
        if !auto_apply_aliases(cx)
            || self.status != TerminalSessionStatus::Active
            || !kun_proto::shell_supported(&self.shell)
        {
            return;
        }
        self.alias_shells.revision += 1;
        self.pending_alias_sync = !self.alias_shells.current.unconfirmed;
        self.try_flush_alias_sync(cx);
    }

    fn try_flush_alias_sync(&mut self, cx: &mut Context<Self>) {
        if !self.pending_alias_sync {
            return;
        }
        if !auto_apply_aliases(cx) {
            self.pending_alias_sync = false;
        } else if !self.alias_shells.typing() && self.alias_ready().is_ok() {
            self.reconcile_aliases(false, cx);
        }
    }

    pub(crate) fn alias_script(&self, aliases: &[CommandAlias]) -> Option<AliasInjection> {
        kun_proto::alias_sync_injection(aliases, &self.shell, self.applied_alias_names())
    }

    fn reconcile_aliases(&mut self, silent: bool, cx: &mut Context<Self>) {
        let shells = &self.alias_shells;
        if let Some(script) = self.alias_script(&shells.definitions) {
            // Only a queued edit is retried on write failure.
            if self
                .send_alias_script(script, None, shells.revision, silent, cx)
                .is_err()
            {
                return;
            }
        } else if !shells.current.conflicts.is_empty() {
            self.alias_shells.current.conflicts.clear();
            cx.emit(AliasStateChanged);
        }
        self.pending_alias_sync = false;
        self.alias_shells.deferred = None;
    }

    pub(super) fn cancel_pending_alias_inject(&mut self, cx: &mut Context<Self>) {
        if let Some(inject) = self
            .alias_inject
            .take_if(|i| matches!(i.phase, Phase::Waiting { .. }))
        {
            self.continue_after_alias(inject.after, cx);
        }
    }

    pub(super) fn stop_automatic_aliases(&mut self, cx: &mut Context<Self>) {
        if let Some(pending) = &mut self.alias_shells.pending {
            pending.automatic = false;
        }
        self.pending_alias_sync = false;
        self.alias_shells.deferred = None;
        let had_prompt = matches!(
            self.alias_inject.as_ref().map(|i| &i.phase),
            Some(Phase::Waiting {
                settle: Some(_),
                ..
            })
        );
        self.cancel_pending_alias_inject(cx);
        if had_prompt {
            self.resume_login_at_prompt(cx);
        }
    }

    /// Prompt detection for alias injection reads the cursor row from the
    /// terminal grid instead of the history line parser. The history parser
    /// stops trusting a line after cursor-movement sequences (common in
    /// Windows shell startup output), which prevented auto-injection.
    fn alias_prompt_ready(&self) -> bool {
        self.status == TerminalSessionStatus::Active
            && self.command_run.is_none()
            && self.capture.is_none()
            && self.ime_marked_text.is_empty()
            && !self.engine.is_alt_screen()
            && self.prompt_at_cursor().is_some()
    }

    pub(super) fn prompt_at_cursor(&self) -> Option<String> {
        let snap = self.engine.snapshot(&self.palette());
        if snap.mode_alt_screen || snap.cursor.row >= snap.rows || snap.cols == 0 {
            return None;
        }
        let col = snap.cursor.col.min(snap.cols);
        if col == 0 {
            return None;
        }
        let start = snap.cursor.row * snap.cols;
        let cells = snap.cells.get(start..start + snap.cols)?;
        // The cursor must be at the end of the line; otherwise the user has
        // typed text or moved the cursor inside an existing line.
        if cells[col..]
            .iter()
            .any(|cell| cell.c != ' ' && cell.c != '\0' && !cell.wide_spacer)
        {
            return None;
        }
        let mut line = String::new();
        for cell in &cells[..col] {
            if !cell.wide_spacer {
                line.push(cell.c);
            }
        }
        (super::history::looks_like_prompt(&line) && syntax::prompt_command(&line).is_none())
            .then_some(line)
    }

    pub(super) fn alias_ime_changed(&mut self, cx: &mut Context<Self>) {
        if !self.ime_marked_text.is_empty() {
            self.clear_pending_shell_settle();
            if let Some(Phase::Waiting { settle, .. }) =
                self.alias_inject.as_mut().map(|i| &mut i.phase)
            {
                *settle = None;
            }
        } else {
            self.observe_alias_output(cx);
        }
    }

    /// Called after history observation for every output chunk.
    pub(super) fn observe_alias_output(&mut self, cx: &mut Context<Self>) {
        if self.alias_shells.waiting() {
            self.observe_shell_change(cx);
            return;
        }
        let Some(inject) = &self.alias_inject else {
            self.try_flush_alias_sync(cx);
            if self.alias_inject.is_none() && self.alias_shells.deferred.is_some() {
                self.observe_deferred_alias_sync(cx);
            }
            return;
        };
        if let Phase::Sent { echo, .. } = &inject.phase {
            if echo.is_done() && self.alias_prompt_ready() {
                self.finish_alias_inject(cx);
            }
            return;
        }
        let ready = self.alias_prompt_ready();
        if let Some(Phase::Waiting { settle, .. }) =
            self.alias_inject.as_mut().map(|i| &mut i.phase)
        {
            if !ready {
                *settle = None;
            } else if settle.is_none() {
                let timer = cx.background_executor().timer(SETTLE);
                *settle = Some(cx.spawn(async move |this, cx| {
                    timer.await;
                    let _ = this.update(cx, |view, cx| view.send_initial_aliases(cx));
                }));
            }
        }
    }

    fn send_initial_aliases(&mut self, cx: &mut Context<Self>) {
        if !auto_apply_aliases(cx) {
            return self.stop_automatic_aliases(cx);
        }
        let ready = !self.alias_shells.waiting() && self.alias_prompt_ready();
        let Some(inject) = self.alias_inject.take_if(|i| {
            let Phase::Waiting {
                settle, deadline, ..
            } = &mut i.phase
            else {
                return false;
            };
            *settle = None;
            ready && Instant::now() < *deadline
        }) else {
            return;
        };
        if let Phase::Waiting { script, .. } = inject.phase {
            let _ = self.send_alias_script(script, inject.after, inject.revision, false, cx);
        }
    }

    fn alias_cursor_context(&self) -> (bool, usize, usize) {
        let snap = self.engine.snapshot(&self.palette());
        let cols = snap.cols.max(1);
        let prompt_cols = snap.cursor.col.min(cols);
        let blank_above = !snap.mode_alt_screen
            && snap.history_size == 0
            && snap.cursor.row < snap.rows
            && snap.cells[..snap.cursor.row * snap.cols]
                .iter()
                .all(|cell| cell.c == ' ' || cell.c == '\0' || cell.wide_spacer);
        (blank_above, cols, prompt_cols)
    }

    /// Every alias write uses the internal transport (including daemon replay
    /// filtering). Bind confirmation to the version that produced the script.
    fn send_alias_script(
        &mut self,
        mut script: AliasInjection,
        after: Option<AfterInject>,
        revision: u64,
        silent: bool,
        cx: &mut Context<Self>,
    ) -> Result<(), &'static str> {
        if self.shell == "posix" {
            script.line = super::internal_script::setup(&script.line);
        } else if self.shell == "powershell" {
            let (clear_screen, cols, prompt_cols) = self.alias_cursor_context();
            script.line = super::internal_script::powershell_setup(
                &script.line,
                clear_screen,
                cols,
                prompt_cols,
            );
        } else if self.shell == "cmd" {
            let (clear_screen, _, _) = self.alias_cursor_context();
            script.line = super::internal_script::cmd_setup(&script.line, clear_screen);
        }
        script.line.push('\r');
        if self.transport.write_alias(script.line.as_bytes()).is_err() {
            self.continue_after_alias(after, cx);
            return Err("发送失败，快捷命令已停止");
        }
        self.command_history.forget();
        self.alias_inject = Some(AliasInject {
            after,
            revision,
            phase: Phase::Sent {
                names: script.names,
                conflicts: Vec::new(),
                echo: Box::default(),
                silent: silent || script.count == 0,
            },
            _timeout: Self::alias_timer(DONE_FALLBACK, cx),
        });
        Ok(())
    }

    fn finish_alias_inject(&mut self, cx: &mut Context<Self>) {
        let Some(inject) = self.alias_inject.take() else {
            return;
        };
        self.command_history.forget();
        let mut login_switch = false;
        if let Phase::Sent {
            names,
            conflicts,
            echo,
            silent,
        } = inject.phase
        {
            let confirmed = echo.is_done();
            if confirmed
                && self.shell == "posix"
                && let Some(user) = self.alias_prompt_user()
            {
                self.alias_shells.current.account = Some(user);
            }
            let state = &mut self.alias_shells.current;
            if confirmed {
                state.revision = Some(inject.revision);
            }
            // Never claim new names on timeout. Recheck them on the next edit.
            state.applied = names
                .into_iter()
                .filter(|name| confirmed || state.applied.contains(name))
                .filter(|name| !conflicts.contains(name))
                .collect();
            state.conflicts = conflicts;
            let applied = state.applied.len();
            cx.emit(AliasStateChanged);
            if !silent {
                if !confirmed {
                    self.show_alias_feedback(
                        crate::i18n::tr("等待提示超时，未确认别名是否生效").to_owned(),
                        false,
                        cx,
                    );
                } else if applied > 0 {
                    self.show_alias_feedback(applied_message(applied), true, cx);
                } else if !state.conflicts.is_empty() {
                    self.show_alias_feedback(crate::i18n::tr("检测到已存在").to_owned(), false, cx);
                }
            }
            // A plain login switch may never receive another prompt.
            login_switch = confirmed
                && matches!(&inject.after, Some(AfterInject::Login(cmd))
                if cmd.steps.is_empty() && cmd.switch_user.is_none() && matches!(syntax::transition(&cmd.command), Some(syntax::Transition::Enter(_))));
        }
        self.continue_after_alias(inject.after, cx);
        if login_switch {
            self.resume_login_at_prompt(cx);
        }
        self.try_flush_alias_sync(cx);
    }

    fn resume_login_at_prompt(&mut self, cx: &mut Context<Self>) {
        if self.awaiting_login_prompt()
            && let Some(prompt) = self.prompt_at_cursor()
        {
            self.observe_command_output(prompt.as_bytes(), cx);
        }
    }

    fn continue_after_alias(&mut self, after: Option<AfterInject>, cx: &mut Context<Self>) {
        match after {
            Some(AfterInject::Login(command)) => self.start_login_command(command, cx),
            Some(AfterInject::Directory) => self.start_pending_directory(cx),
            None => {}
        }
    }

    pub(super) fn clear_alias_inject(&mut self) {
        self.alias_shells = Shells::default();
        self.alias_inject = None;
        self.alias_feedback = None;
        self.pending_alias_sync = false;
        self.alias_shells.deferred = None;
    }

    pub(crate) fn alias_ready(&self) -> Result<(), &'static str> {
        if !kun_proto::shell_supported(&self.shell) {
            return Err("当前 Shell 暂不支持自动注入");
        }
        if self.alias_inject.is_some() || self.alias_shells.waiting() || !self.alias_prompt_ready()
        {
            return Err("请先回到空闲的命令提示符");
        }
        Ok(())
    }

    /// Manual application is allowed even when automation is disabled.
    pub(crate) fn apply_alias_script(
        &mut self,
        script: AliasInjection,
        cx: &mut Context<Self>,
    ) -> Result<(), &'static str> {
        self.alias_ready()?;
        self.send_alias_script(script, None, self.alias_shells.revision, false, cx)?;
        self.alias_shells.current.unconfirmed = false;
        self.pending_alias_sync = false;
        self.alias_shells.deferred = None;
        Ok(())
    }

    fn show_alias_feedback(&mut self, text: String, success: bool, cx: &mut Context<Self>) {
        let timer = cx.background_executor().timer(FEEDBACK);
        self.alias_feedback = Some(AliasFeedback {
            text,
            success,
            _timer: cx.spawn(async move |this, cx| {
                timer.await;
                let _ = this.update(cx, |view, cx| {
                    view.alias_feedback = None;
                    cx.notify();
                });
            }),
        });
        cx.notify();
    }

    pub(super) fn render_alias_feedback(&self, theme: &KunTheme) -> Option<AnyElement> {
        let feedback = self.alias_feedback.as_ref()?;
        let color = if feedback.success {
            theme.accent_text()
        } else {
            theme.error_text()
        };
        Some(
            div()
                .absolute()
                .top(px(8.))
                .right(px(18.))
                .max_w(relative(0.9))
                .occlude()
                .px(px(10.))
                .py(px(7.))
                .rounded(px(7.))
                .bg(theme.surface)
                .border_1()
                .border_color(color.opacity(0.4))
                .text_xs()
                .text_color(color)
                .child(feedback.text.clone())
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::AliasEcho;

    fn feed_all(filter: &mut AliasEcho, chunks: &[&str]) -> Vec<u8> {
        let mut out = Vec::new();
        for chunk in chunks {
            out.extend(filter.feed(chunk.as_bytes()));
        }
        out
    }

    #[test]
    fn hides_colored_redraw_echo_until_the_next_prompt() {
        let mut filter = AliasEcho::new();
        // PSReadLine style: colored tokens, cursor repositioning and a redraw
        // of the prompt while the input is still being edited.
        let echo = [
            "\x1b[?25lif (!(Get-Command ",
            "\x1b[94m'll'\x1b[0m -ErrorAction SilentlyContinue)) { ",
            "\x1b[32mfunction\x1b[0m global:ll { \x1b[33mls\x1b[0m \x1b[33m@args\x1b[0m } }",
            "\r\n",
        ];
        let out = feed_all(&mut filter, &echo);
        assert!(out.is_empty());
        assert!(!filter.is_done());
        // A prompt rendered while still editing before the newline must not
        // end hiding early.
        let mut editing = AliasEcho::new();
        let mid = feed_all(
            &mut editing,
            &["\x1b[?25lPS C:\\Users\\tester> ", "\x1b[?25h", "if ("],
        );
        assert!(mid.is_empty());
        assert!(!editing.is_done());

        // The real next prompt after the line break completes hiding and is
        // swallowed too: the original prompt already on screen stays as-is.
        let prompt = filter.feed(br"PS C:\Users\tester> ");
        assert!(filter.is_done());
        assert!(prompt.is_empty());
        // Later output passes through unchanged.
        assert_eq!(filter.feed(b"ll"), b"ll");
    }

    #[test]
    fn hides_plain_posix_echo_followed_by_output_and_prompt() {
        let mut filter = AliasEcho::new();
        let out = feed_all(
            &mut filter,
            &[
                "type ll || alias ll='ls -l'\r",
                "\nsh: 1: warning\r\nuser@host ~ % ",
            ],
        );
        assert!(out.is_empty());
        assert!(filter.is_done());
    }

    #[test]
    fn waits_for_newline_before_accepting_a_prompt_like_line() {
        let mut filter = AliasEcho::new();
        let out = feed_all(
            &mut filter,
            &["PS C:\\Users\\tester> ", "echo PS C:\\Users\\tester>"],
        );
        assert!(out.is_empty());
        assert!(!filter.is_done());
    }
}
