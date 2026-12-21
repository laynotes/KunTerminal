//! Command alias injection into the active shell.
//!
//! Lines are written directly to the PTY transport and never go through
//! history tracking or bracketed paste, so they produce no command block.
//! New sessions get an initial guarded script; later config edits are
//! reconciled into already-open shells as soon as they are idle at a prompt.
use std::time::{Duration, Instant};

use gpui_kit::{AnyElement, Context, EventEmitter, Task, div, prelude::*, px, relative};
use kun_proto::{CommandAlias, CustomCommand};
use kun_terminal::TerminalEngine;

use super::{KunTheme, TerminalSessionStatus, TerminalView};
use crate::persistence::auto_apply_aliases;

/// Emitted when injected aliases or conflicts for this session change.
pub(crate) struct AliasStateChanged;
impl EventEmitter<AliasStateChanged> for TerminalView {}

const SETTLE: Duration = Duration::from_millis(250);
const TIMEOUT: Duration = Duration::from_secs(8);
const DONE_FALLBACK: Duration = Duration::from_millis(1500);
const FEEDBACK: Duration = Duration::from_secs(3);

pub(crate) enum AfterInject {
    Login(CustomCommand),
    Directory,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Waiting for an idle shell prompt that is safe to type at.
    Waiting,
    /// The line was written; waiting for the prompt to return.
    Sent,
}

pub(super) struct AliasInject {
    line: String,
    names: Vec<String>,
    after: Option<AfterInject>,
    phase: Phase,
    deadline: Instant,
    settle: Option<Task<()>>,
    // Dropping the task cancels the deadline timer.
    _timeout: Option<Task<()>>,
    fallback: Option<Task<()>>,
    /// Reconcile writes that only remove aliases do not show a toast.
    silent: bool,
}

pub(super) struct AliasFeedback {
    text: String,
    success: bool,
    _timer: Task<()>,
}

/// Swallows all terminal output from the moment an alias line is written
/// until the next shell prompt appears, so injection never shows the command
/// or its echo (Windows shells re-render highlighted input with cursor moves,
/// which makes byte-for-byte echo filtering unreliable).
pub(super) struct AliasEcho {
    probe: EchoProbe,
    done: bool,
}

#[derive(Default)]
struct EchoProbe {
    parser: vte::Parser,
    state: EchoState,
}

#[derive(Default)]
struct EchoState {
    line: String,
    carriage: bool,
    saw_newline: bool,
    conflicts: Vec<String>,
}

impl vte::Perform for EchoState {
    fn print(&mut self, c: char) {
        if self.carriage {
            self.carriage = false;
            self.line.clear();
        }
        if self.line.len() < 512 {
            self.line.push(c);
        }
    }

    fn execute(&mut self, byte: u8) {
        match byte {
            b'\r' => self.carriage = true,
            b'\n' => {
                // Match a complete output line, never the echoed guard
                // command. VTE keeps split UTF-8/ANSI sequences and CRLF
                // across reads. cmd.exe can leave a space before "||".
                if let Some(name) = self
                    .line
                    .trim_end()
                    .strip_prefix(kun_proto::ALIAS_CONFLICT_MARKER)
                    .and_then(|suffix| suffix.strip_prefix(' '))
                    && !name.is_empty()
                    && !name.contains(char::is_whitespace)
                {
                    self.conflicts.push(name.to_owned());
                }
                self.carriage = false;
                self.line.clear();
                self.saw_newline = true;
            }
            8 => {
                self.line.pop();
            }
            b'\t' => self.print(' '),
            _ => {}
        }
    }

    fn csi_dispatch(&mut self, params: &vte::Params, _: &[u8], _: bool, action: char) {
        match action {
            'K' if params.iter().next() == Some(&[2]) => self.line.clear(),
            'J' if matches!(params.iter().next(), Some([2] | [3])) => self.line.clear(),
            'H' | 'f' => {
                self.line.clear();
                self.carriage = false;
            }
            _ => {}
        }
    }

    fn osc_dispatch(&mut self, _: &[&[u8]], _: bool) {}
}

impl EchoProbe {
    fn feed(&mut self, bytes: &[u8]) {
        self.parser.advance(&mut self.state, bytes);
    }

    /// A prompt is only accepted after a line break following the injected
    /// command, so prompt text re-rendered while editing cannot end hiding early.
    fn at_prompt(&self) -> bool {
        self.state.saw_newline && super::history::looks_like_prompt(&self.state.line)
    }
}

impl AliasEcho {
    fn new() -> Self {
        Self {
            probe: EchoProbe::default(),
            done: false,
        }
    }

    fn feed(&mut self, bytes: &[u8]) -> Vec<u8> {
        if self.done {
            return bytes.to_vec();
        }
        self.probe.feed(bytes);
        if self.probe.at_prompt() {
            self.done = true;
        }
        Vec::new()
    }

    fn is_done(&self) -> bool {
        self.done
    }
}

pub(crate) fn applied_message(count: usize) -> String {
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

    /// Names this client has injected into the current shell, so later edits
    /// can overwrite or remove only our own definitions.
    pub(crate) fn applied_alias_names(&self) -> &[String] {
        &self.applied_aliases
    }

    /// Alias names that already existed in this shell and were left untouched.
    pub(crate) fn alias_conflicts(&self) -> &[String] {
        &self.alias_conflicts
    }

    /// Filter output before it reaches the terminal grid. Returns `None` when
    /// no alias echo filter is active.
    pub(super) fn hide_alias_echo(&mut self, bytes: &[u8]) -> Option<Vec<u8>> {
        let filter = self.alias_echo.as_mut()?;
        let output = filter.feed(bytes);
        // Commit each completed marker immediately. The fallback may fire
        // between the conflict response and a delayed or missing prompt.
        for name in filter.probe.state.conflicts.drain(..) {
            if self
                .alias_inject
                .as_ref()
                .is_some_and(|inject| inject.names.contains(&name))
                && !self.pending_alias_conflicts.contains(&name)
            {
                self.pending_alias_conflicts.push(name);
            }
        }
        if filter.is_done() {
            self.alias_echo = None;
        }
        Some(output)
    }

    fn inject_fallback_task(cx: &mut Context<Self>) -> Task<()> {
        let timer = cx.background_executor().timer(DONE_FALLBACK);
        cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |view, cx| {
                if view
                    .alias_inject
                    .as_ref()
                    .is_some_and(|inject| inject.phase == Phase::Sent)
                {
                    view.finish_alias_inject(cx);
                }
            });
        })
    }

    /// Queue aliases for a freshly attached session. `after` runs once the
    /// injection finished (or was skipped/cancelled), so login commands never
    /// share a line with alias declarations.
    pub(crate) fn start_alias_injection(
        &mut self,
        line: String,
        count: usize,
        names: Vec<String>,
        after: Option<AfterInject>,
        cx: &mut Context<Self>,
    ) {
        self.alias_inject = None;
        if !auto_apply_aliases(cx) || line.is_empty() || count == 0 {
            self.continue_after_alias(after, cx);
            return;
        }
        let timer = cx.background_executor().timer(TIMEOUT);
        let timeout = cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |view, cx| {
                if view
                    .alias_inject
                    .as_ref()
                    .is_some_and(|inject| inject.phase == Phase::Waiting)
                {
                    view.finish_alias_inject(cx);
                }
            });
        });
        self.alias_inject = Some(AliasInject {
            line,
            names,
            after,
            phase: Phase::Waiting,
            deadline: Instant::now() + TIMEOUT,
            settle: None,
            _timeout: Some(timeout),
            fallback: None,
            silent: false,
        });
    }

    /// Reconcile the current shell with an edited alias list. Applies now when
    /// the shell is idle at a prompt, otherwise waits for the next prompt.
    pub(crate) fn sync_aliases(&mut self, aliases: &[CommandAlias], cx: &mut Context<Self>) {
        if !auto_apply_aliases(cx)
            || self.status != TerminalSessionStatus::Active
            || !kun_proto::shell_supported(&self.shell)
        {
            return;
        }
        self.pending_alias_sync = Some(aliases.to_vec());
        self.try_flush_alias_sync(cx);
    }

    fn try_flush_alias_sync(&mut self, cx: &mut Context<Self>) {
        if self.alias_inject.is_some() || self.pending_alias_sync.is_none() {
            return;
        }
        if !auto_apply_aliases(cx) {
            self.pending_alias_sync = None;
            return;
        }
        if self.alias_ready().is_err() {
            return;
        }
        let Some(desired) = self.pending_alias_sync.clone() else {
            return;
        };
        let Some(sync) =
            kun_proto::alias_sync_injection(&desired, &self.shell, &self.applied_aliases)
        else {
            self.pending_alias_sync = None;
            if !self.alias_conflicts.is_empty() {
                self.alias_conflicts.clear();
                cx.emit(AliasStateChanged);
            }
            return;
        };
        let payload = format!("{}\r", sync.line);
        if self.transport.write(payload.as_bytes()).is_err() {
            return;
        }
        self.pending_alias_conflicts.clear();
        self.alias_echo = Some(AliasEcho::new());
        self.command_history.forget();
        let fallback = Self::inject_fallback_task(cx);
        self.alias_inject = Some(AliasInject {
            line: sync.line,
            names: sync.names,
            after: None,
            phase: Phase::Sent,
            deadline: Instant::now() + TIMEOUT,
            settle: None,
            _timeout: None,
            fallback: Some(fallback),
            silent: sync.count == 0,
        });
        self.pending_alias_sync = None;
    }

    /// Manual input takes priority over a still-pending injection. A deferred
    /// login command/directory continues exactly as it would without aliases.
    pub(super) fn cancel_pending_alias_inject(&mut self, cx: &mut Context<Self>) {
        if self
            .alias_inject
            .as_ref()
            .is_some_and(|inject| inject.phase == Phase::Waiting)
            && let Some(inject) = self.alias_inject.take()
        {
            self.continue_after_alias(inject.after, cx);
        }
    }

    /// Stop only pending automatic writes. Already sent scripts still need
    /// their echo filtered and ownership/conflict information collected.
    pub(super) fn stop_automatic_aliases(&mut self, cx: &mut Context<Self>) {
        self.pending_alias_sync = None;
        let had_prompt = self.alias_inject.as_ref().is_some_and(|inject| {
            inject.phase == Phase::Waiting && inject.settle.is_some()
        });
        self.cancel_pending_alias_inject(cx);
        // If the prompt already arrived, there will be no alias echo or
        // second prompt to wake the deferred login/directory action.
        if had_prompt && self.awaiting_login_prompt()
            && let Some(line) = self.prompt_at_cursor()
        {
            self.observe_command_output(line.as_bytes(), cx);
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

    fn prompt_at_cursor(&self) -> Option<String> {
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
        super::history::looks_like_prompt(&line).then_some(line)
    }

    /// Called after history observation for every output chunk.
    pub(super) fn observe_alias_output(&mut self, cx: &mut Context<Self>) {
        let phase = self.alias_inject.as_ref().map(|inject| inject.phase);
        match phase {
            Some(Phase::Waiting) => {
                let ready = self.alias_prompt_ready();
                let Some(inject) = self.alias_inject.as_mut() else {
                    return;
                };
                if !ready {
                    inject.settle = None;
                    return;
                }
                if inject.settle.is_none() {
                    let timer = cx.background_executor().timer(SETTLE);
                    inject.settle = Some(cx.spawn(async move |this, cx| {
                        timer.await;
                        let _ = this.update(cx, |view, cx| view.send_alias_inject(cx));
                    }));
                }
            }
            Some(Phase::Sent) => {
                // While hiding the echo, completion comes from the raw prompt
                // probe; the visible grid still shows the old prompt.
                let completed = match &self.alias_echo {
                    Some(filter) => filter.is_done(),
                    None => self.alias_prompt_ready(),
                };
                if completed {
                    self.finish_alias_inject(cx);
                }
            }
            None => {}
        }
        if self.alias_inject.is_none() {
            self.try_flush_alias_sync(cx);
        }
    }

    fn send_alias_inject(&mut self, cx: &mut Context<Self>) {
        if !auto_apply_aliases(cx) {
            self.stop_automatic_aliases(cx);
            return;
        }
        let ready = self.alias_prompt_ready();
        let Some(mut inject) = self.alias_inject.take() else {
            return;
        };
        inject.settle = None;
        if inject.phase != Phase::Waiting
            || !ready
            || Instant::now() >= inject.deadline
        {
            self.alias_inject = Some(inject);
            return;
        }
        let mut payload = Vec::with_capacity(inject.line.len() + 1);
        payload.extend_from_slice(inject.line.as_bytes());
        payload.push(b'\r');
        if self.transport.write(&payload).is_err() {
            self.continue_after_alias(inject.after, cx);
            return;
        }
        inject.phase = Phase::Sent;
        self.pending_alias_conflicts.clear();
        self.alias_echo = Some(AliasEcho::new());
        self.command_history.forget();
        inject.fallback = Some(Self::inject_fallback_task(cx));
        self.alias_inject = Some(inject);
    }

    fn finish_alias_inject(&mut self, cx: &mut Context<Self>) {
        let Some(inject) = self.alias_inject.take() else {
            return;
        };
        self.command_history.forget();
        // An active echo filter means the fallback fired before the prompt.
        let confirmed = self.alias_echo.take().is_none();
        if inject.phase == Phase::Sent {
            let conflicts = std::mem::take(&mut self.pending_alias_conflicts);
            // Never claim new names on timeout. A later edit must probe
            // them again instead of overwriting or deleting user aliases.
            self.applied_aliases = inject
                .names
                .into_iter()
                .filter(|name| confirmed || self.applied_aliases.contains(name))
                .filter(|name| !conflicts.contains(name))
                .collect();
            let applied = self.applied_aliases.len();
            self.alias_conflicts = conflicts;
            cx.emit(AliasStateChanged);
            if !inject.silent {
                if !confirmed {
                    self.show_alias_feedback(
                        crate::i18n::tr("等待提示超时，未确认别名是否生效").to_owned(),
                        false,
                        cx,
                    );
                } else if applied > 0 {
                    self.show_alias_feedback(applied_message(applied), true, cx);
                } else if !self.alias_conflicts.is_empty() {
                    self.show_alias_feedback(
                        crate::i18n::tr("检测到已存在").to_owned(),
                        false,
                        cx,
                    );
                }
            }
        }
        self.continue_after_alias(inject.after, cx);
        self.try_flush_alias_sync(cx);
    }

    fn continue_after_alias(&mut self, after: Option<AfterInject>, cx: &mut Context<Self>) {
        match after {
            Some(AfterInject::Login(command)) => self.start_login_command(command, cx),
            Some(AfterInject::Directory) => self.start_pending_directory(cx),
            None => {}
        }
    }

    pub(super) fn clear_alias_inject(&mut self) {
        self.alias_inject = None;
        self.alias_feedback = None;
        self.alias_echo = None;
        self.applied_aliases.clear();
        self.alias_conflicts.clear();
        self.pending_alias_conflicts.clear();
        self.pending_alias_sync = None;
    }

    pub(crate) fn alias_ready(&self) -> Result<(), &'static str> {
        if !kun_proto::shell_supported(&self.shell) {
            return Err("当前 Shell 暂不支持自动注入");
        }
        if self.alias_inject.is_some() || !self.alias_prompt_ready() {
            return Err("请先回到空闲的命令提示符");
        }
        Ok(())
    }

    /// Write the alias line now (manual "apply to current session" action).
    /// Reuses the post-send state so feedback, prompt tracking and any deferred
    /// login command behave the same as for automatic injection.
    pub(crate) fn apply_alias_script(
        &mut self,
        line: String,
        count: usize,
        names: Vec<String>,
        cx: &mut Context<Self>,
    ) -> Result<(), &'static str> {
        self.alias_ready()?;
        let after = self
            .alias_inject
            .take()
            .and_then(|inject| inject.after);
        let payload = format!("{line}\r");
        if self.transport.write(payload.as_bytes()).is_err() {
            self.continue_after_alias(after, cx);
            return Err("发送失败，快捷命令已停止");
        }
        self.pending_alias_conflicts.clear();
        self.alias_echo = Some(AliasEcho::new());
        self.command_history.forget();
        let fallback = Self::inject_fallback_task(cx);
        self.alias_inject = Some(AliasInject {
            line,
            names,
            after,
            phase: Phase::Sent,
            deadline: Instant::now() + TIMEOUT,
            settle: None,
            _timeout: None,
            fallback: Some(fallback),
            silent: count == 0,
        });
        self.pending_alias_sync = None;
        Ok(())
    }

    pub(crate) fn notify_aliases_applied(&mut self, count: usize, cx: &mut Context<Self>) {
        self.show_alias_feedback(applied_message(count), true, cx);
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
            &[
                "\x1b[?25lPS C:\\Users\\tester> ",
                "\x1b[?25h",
                "if (",
            ],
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
            &[
                "PS C:\\Users\\tester> ",
                "echo PS C:\\Users\\tester>",
            ],
        );
        assert!(out.is_empty());
        assert!(!filter.is_done());
    }
}
