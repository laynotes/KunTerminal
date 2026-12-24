//! A run belongs to one live terminal. It only examines output that arrived
//! since its last write, never the terminal grid, clipboard, AI or old history.
mod switch_echo;
mod switch_user;
pub(super) use switch_echo::compact_replay;

use std::collections::VecDeque;
use std::time::{Duration, Instant};
use switch_user::{Handshake, Signal};
pub(crate) use switch_user::{SwitchPlan, resolve_switch, su_target, switch_password, valid_su_user};

use gpui_kit::{AnyElement, Context, Task, div, prelude::*, px};
use kun_proto::{CommandStep, CustomCommand};
use kun_terminal::TerminalEngine;
use vte::{Parser, Perform};

use super::aliases::syntax::{self, Transition};
use super::{KunTheme, TerminalSessionStatus, TerminalView};
use crate::i18n::tr;
use crate::persistence::DesktopRuntime;
use crate::views::controls::micro_button;

const STEP_TIMEOUT: Duration = Duration::from_secs(10);
// A packet may end in the middle of a line (e.g. "Password: ... expired").
// Only act if the prompt is still at the cursor after output settles.
const SETTLE: Duration = Duration::from_millis(120);
const TIMED_OUT: &str = "等待提示超时，快捷命令已停止";
const UNEXPECTED: &str = "未收到预期提示，快捷命令已停止";
const MAX_WAIT_LEN: usize = 512;

use kun_core::switch_user::is_password_prompt;

fn shell_prompt(line: &str) -> bool {
    line.trim_end().ends_with(['$', '#', '%', '>', '❯', '➜'])
}

/// Check the whole sequence again at runtime, before sending even the first
/// line. Only the editor may leave an existing masked field blank.
pub(crate) fn validate_step(
    step: &CommandStep,
    index: usize,
    keep_saved: bool,
) -> Result<(), &'static str> {
    if step.wait_for.len() > MAX_WAIT_LEN
        || step.wait_for.chars().any(char::is_control)
        || step.send.chars().any(char::is_control)
    {
        return Err("步骤请使用单行文本，等待文本不能超过 512 字节。");
    }
    if index > 0 && step.wait_for.trim().is_empty() {
        return Err("除第一步外，必须填写等待文本。");
    }
    if is_password_prompt(&step.wait_for) != step.secret || (index == 0 && step.secret) {
        return Err("密码提示请使用密码步骤。");
    }
    if (step.secret && !keep_saved && step.send.is_empty())
        || (!step.secret && step.send.trim().is_empty())
    {
        return Err("每个步骤都需要填写发送内容。");
    }
    Ok(())
}

#[derive(Default)]
struct PromptLine {
    text: String,
    failed: bool,
    overflow: bool,
}

impl PromptLine {
    fn check_failure(&mut self) {
        let text = self.text.to_ascii_lowercase();
        self.failed |= [
            "authentication failure",
            "authentication failed",
            "sorry, try again",
            "incorrect password",
            "permission denied",
            "su: sorry",
            "认证失败",
            "鉴定故障",
            "验证失败",
            "密码错误",
            "密码不正确",
            "权限不够",
            "拒绝访问",
        ]
        .iter()
        .any(|phrase| text.contains(phrase));
    }

    fn new_line(&mut self) {
        self.check_failure();
        self.text.clear();
        self.overflow = false;
    }
}

impl Perform for PromptLine {
    fn print(&mut self, c: char) {
        if self.text.len() >= 4096 {
            self.overflow = true;
        } else {
            self.text.push(c);
        }
    }

    fn execute(&mut self, byte: u8) {
        match byte {
            b'\n' | b'\r' => self.new_line(),
            8 => {
                self.text.pop();
            }
            b'\t' => self.print(' '),
            _ => {}
        }
    }

    fn csi_dispatch(&mut self, params: &vte::Params, _: &[u8], _: bool, action: char) {
        // Ignore colors, bracketed paste mode, etc. Don't concatenate text
        // across a cleared line or an explicit cursor reposition.
        match action {
            'K' if params.iter().next() == Some(&[2]) => self.new_line(),
            'H' | 'f' | 'G' | 'A' | 'B' | 'C' | 'D' => self.new_line(),
            _ => {}
        }
    }
}

#[derive(Default)]
struct Prompt {
    parser: Parser,
    line: PromptLine,
    bytes: usize,
}

#[derive(PartialEq, Eq, Debug)]
enum Match {
    Waiting,
    Ready,
    Verified,
    Failed(&'static str),
    Stop(&'static str),
}

impl Prompt {
    fn observe(&mut self, bytes: &[u8], step: &CommandStep) -> Match {
        self.parser.advance(&mut self.line, bytes);
        self.line.check_failure();
        if self.line.failed {
            return Match::Stop("认证或授权失败，快捷命令已停止");
        }
        if self.line.overflow {
            return Match::Waiting;
        }
        let line = self.line.text.trim_end();
        if is_password_prompt(line) {
            // For secrets require a whole password prompt, never a suffix,
            // pattern in a previous line or the echo of a shell command.
            return if step.secret {
                Match::Ready
            } else {
                Match::Stop(UNEXPECTED)
            };
        }
        if step.secret {
            return if shell_prompt(line) {
                Match::Stop(UNEXPECTED)
            } else {
                Match::Waiting
            };
        }
        let wait = step.wait_for.trim();
        if (wait.is_empty() && shell_prompt(line)) || (!wait.is_empty() && line.ends_with(wait)) {
            Match::Ready
        } else {
            Match::Waiting
        }
    }
}

pub(super) struct CommandRun {
    remaining: VecDeque<CommandStep>,
    total: usize,
    login: bool,
    plain: bool,
    prompt: Prompt,
    switch: Option<Handshake>,
    alias_origin: Option<String>,
    deadline: Instant,
    // Dropping the run (including manual input, disconnect and reconnect)
    // cancels both tasks. Neither task owns a command or a transport.
    timeout: Option<Task<()>>,
    settle: Option<Task<()>>,
}

pub(super) struct SwitchFeedback {
    label: &'static str,
    account: String,
    success: bool,
    _timer: Task<()>,
}

impl CommandRun {
    fn observe(&mut self, bytes: &[u8]) -> Match {
        self.prompt.bytes += bytes.len();
        if self.prompt.bytes > 1024 * 1024 {
            return Match::Stop(UNEXPECTED);
        }
        let Some(switch) = &mut self.switch else {
            return self.prompt.observe(bytes, &self.remaining[0]);
        };
        match switch.observe(&mut self.prompt.parser, bytes) {
            Signal::Waiting => Match::Waiting,
            Signal::Ready => Match::Ready,
            Signal::Verified => Match::Verified,
            Signal::Failed(message) => Match::Failed(message),
            Signal::Interrupted => Match::Stop("切换用户已中断，未发送密码"),
        }
    }

    fn new(command: CustomCommand, login: bool) -> Result<Self, &'static str> {
        let plain = command.steps.is_empty() && command.switch_user.is_none();
        let mut switch = None;
        let remaining: VecDeque<_> = if let Some(plan) = resolve_switch(&command) {
            if command.switch_user.is_some() {
                let password =
                    switch_password(&command).map_err(|_| "请重新设置快捷命令密码")?;
                if password
                    .as_deref()
                    .is_some_and(|pw| pw.chars().any(char::is_control))
                {
                    return Err("步骤请使用单行文本，等待文本不能超过 512 字节。");
                }
                let (send, handshake) = Handshake::new(plan, password.is_some());
                switch = Some(handshake);
                let mut steps = VecDeque::new();
                steps.push_back(CommandStep {
                    send,
                    ..Default::default()
                });
                if let Some(password) = password {
                    steps.push_back(CommandStep {
                        wait_for: "Password:".into(),
                        send: password,
                        secret: true,
                        ..Default::default()
                    });
                }
                steps
            } else {
                for (index, step) in command.steps.iter().enumerate() {
                    validate_step(step, index, false)?;
                }
                let (send, handshake) = Handshake::new(plan, true);
                switch = Some(handshake);
                let mut steps = command.steps;
                // The server executes any second hop only if authentication
                // succeeds. There is no third client write, even on failure.
                steps.truncate(2);
                steps[0].send = send;
                steps.into()
            }
        } else if plain {
            if !login || command.command.trim().is_empty() {
                return Err("找不到指定的快捷命令");
            }
            [CommandStep {
                send: command.command,
                ..Default::default()
            }]
            .into()
        } else {
            for (index, step) in command.steps.iter().enumerate() {
                validate_step(step, index, false)?;
            }
            command.steps.into()
        };
        Ok(Self {
            total: remaining.len(),
            remaining,
            login,
            plain,
            prompt: Prompt::default(),
            switch,
            alias_origin: None,
            deadline: Instant::now() + STEP_TIMEOUT,
            timeout: None,
            settle: None,
        })
    }
}

impl TerminalView {
    fn switch_at_prompt(&self) -> bool {
        if self.history_at_prompt() {
            return true;
        }
        if self.status != TerminalSessionStatus::Active
            || self.command_run.is_some()
            || self.capture.is_some()
            || !self.ime_marked_text.is_empty()
            || self.engine.is_alt_screen()
            || self.history_in_command()
        {
            return false;
        }
        let Some(line) = self.prompt_at_cursor() else {
            return false;
        };
        if self.history_dirty()
            && let Some(known) = self.history_known_prompt()
            && line.trim_end() != known.trim_end()
        {
            return false;
        }
        true
    }

    /// Recheck the live pane and the saved template before a status-bar
    /// action. The profile may have been edited while the menu was open.
    pub(crate) fn run_switch_command(
        &mut self,
        id: &str,
        target: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.switch_at_prompt() {
            self.notice(tr("请等待终端空闲后再切换用户"), cx);
            return false;
        }
        match cx
            .global::<DesktopRuntime>()
            .config
            .read_command_with_secrets(id)
        {
            Ok(command) if su_target(&command) == Some(target) => {
                self.start_command(command, false, cx);
                self.command_run.is_some()
            }
            Ok(_) => {
                self.notice(tr("切换用户命令已修改，请重新选择"), cx);
                false
            }
            Err(err) => {
                self.notice(&crate::i18n::error(&err), cx);
                false
            }
        }
    }

    pub(crate) fn run_interactive_command(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.command_run.is_some() || self.capture.is_some() {
            self.notice(tr("终端未连接或仍在等待上一条命令。"), cx);
            return;
        }
        match cx
            .global::<DesktopRuntime>()
            .config
            .read_command_with_secrets(id)
        {
            Ok(command) => self.start_command(command, false, cx),
            Err(err) => self.notice(&crate::i18n::error(&err), cx),
        }
    }

    pub(crate) fn start_login_command(&mut self, command: CustomCommand, cx: &mut Context<Self>) {
        if self.connection_id.is_some() {
            self.start_command(command, true, cx);
        }
    }

    fn start_command(&mut self, command: CustomCommand, login: bool, cx: &mut Context<Self>) {
        if self.status != TerminalSessionStatus::Active
            || self.command_run.is_some()
            || self.capture.is_some()
        {
            return;
        }
        if self.engine.is_alt_screen() || !self.ime_marked_text.is_empty() {
            self.notice(tr(UNEXPECTED), cx);
            return;
        }
        let mut run = match CommandRun::new(command, login) {
            Ok(run) => run,
            Err(reason) => {
                self.notice(tr(reason), cx);
                return;
            }
        };
        self.switch_feedback = None;
        if let Some(switch) = &run.switch
            && (matches!(self.shell_os.as_str(), "windows" | "macos")
                || (self.connection_id.is_none() && !cfg!(target_os = "linux")))
        {
            self.show_switch_feedback(
                switch.unsupported_label(),
                switch.target.clone(),
                false,
                cx,
            );
            return;
        }
        // For a switch we can send the non-secret bootstrap as soon as SSH
        // opens the shell. Only live bytes can unlock the password write.
        if run.switch.is_some() {
            run.alias_origin = self.alias_prompt_user();
        }
        if run.switch.is_some() || (!login && run.remaining[0].wait_for.trim().is_empty()) {
            self.dispatch_step(run, cx);
        } else {
            self.wait_for_step(run, cx);
        }
    }

    fn wait_for_step(&mut self, mut run: CommandRun, cx: &mut Context<Self>) {
        run.prompt = Prompt::default();
        run.settle = None;
        run.deadline = Instant::now() + STEP_TIMEOUT;
        let timer = cx.background_executor().timer(STEP_TIMEOUT);
        run.timeout = Some(cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |view, cx| {
                if let Some(switch) = view.take_command_run().and_then(|run| run.switch) {
                    // Once the credential has been consumed, do not send a
                    // blind Ctrl+C to a potentially active target session.
                    let label = if switch.awaiting_reader() {
                        let _ = view.transport.write(b"\x03");
                        switch_user::TIMEOUT
                    } else {
                        switch_user::UNVERIFIED
                    };
                    view.show_switch_feedback(label, switch.target, false, cx);
                } else {
                    view.notice(tr(TIMED_OUT), cx);
                }
            });
        }));
        self.command_run = Some(run);
        cx.notify();
    }

    // A cancelled or timed-out match may just be an ordinary partial path.
    // Never lose it when dropping the command that owns the display buffer.
    pub(super) fn take_command_run(&mut self) -> Option<CommandRun> {
        let run = self.command_run.take()?;
        if let Some(switch) = &run.switch
            && !switch.pending_echo.is_empty()
        {
            self.output.feed(&mut self.engine, &switch.pending_echo);
        }
        Some(run)
    }

    // A switch starts a foreground reader with echo disabled. Interrupt it
    // on cancellation so its exit trap restores the user's terminal settings.
    pub(super) fn cancel_command_run(&mut self) -> bool {
        if self
            .take_command_run()
            .is_some_and(|run| run.switch.is_some_and(|switch| switch.awaiting_reader()))
        {
            let _ = self.transport.write(b"\x03");
            return true;
        }
        false
    }

    pub(super) fn cancel_command_with_feedback(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(switch) = self.take_command_run().and_then(|run| run.switch) else {
            return false;
        };
        self.cancel_alias_shell(cx);
        let _ = self.transport.write(b"\x03");
        self.show_switch_feedback("已中断切换，请核对当前用户", switch.target, false, cx);
        true
    }

    fn show_switch_feedback(
        &mut self,
        label: &'static str,
        account: String,
        success: bool,
        cx: &mut Context<Self>,
    ) {
        let timer = cx
            .background_executor()
            .timer(Duration::from_secs(if success { 3 } else { 8 }));
        self.switch_feedback = Some(SwitchFeedback {
            label,
            account,
            success,
            _timer: cx.spawn(async move |this, cx| {
                timer.await;
                let _ = this.update(cx, |view, cx| {
                    view.switch_feedback = None;
                    cx.notify();
                });
            }),
        });
        cx.notify();
    }

    pub(super) fn awaiting_login_prompt(&self) -> bool {
        self.command_run.as_ref().is_some_and(|run| {
            run.switch.is_none() && run.login && run.remaining.len() == run.total
        })
    }

    pub(super) fn compact_switch_echo(&mut self, bytes: &[u8]) -> Option<Vec<u8>> {
        let switch = self.command_run.as_mut()?.switch.as_mut()?;
        switch.compact_echo(bytes)
    }

    pub(super) fn observe_command_output(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        if self.switch_feedback.as_ref().is_some_and(|feedback| {
            feedback.success && self.reported_user() != Some(&feedback.account)
        }) {
            self.switch_feedback = None;
        }
        let Some(run) = self.command_run.as_mut() else {
            return;
        };
        if run.switch.is_none() {
            run.settle = None;
        }
        let outcome = if self.engine.is_alt_screen() {
            Match::Stop(UNEXPECTED)
        } else {
            run.observe(bytes)
        };
        match outcome {
            Match::Waiting => {}
            Match::Failed(message) => {
                if let Some(switch) = self.take_command_run().and_then(|run| run.switch) {
                    self.show_switch_feedback(message, switch.target, false, cx);
                }
            }
            Match::Verified => {
                if run.settle.is_some() {
                    return;
                }
                let Some(switch) = &run.switch else { return };
                let target = switch.target.clone();
                let nonce = switch.nonce().to_owned();
                let from = run.alias_origin.take();
                let timer = cx.background_executor().timer(SETTLE);
                run.settle = Some(cx.spawn(async move |this, cx| {
                    timer.await;
                    let _ = this.update(cx, |view, cx| {
                        if let Some(run) = view.command_run.take()
                            && let Some(switch) = run.switch
                        {
                            view.set_switch_identity(switch.target.clone());
                            view.show_switch_feedback("已切换到", switch.target, true, cx);
                            view.observe_shell_change(cx);
                        }
                    });
                }));
                // Block parent-shell edits as soon as the child is live, even
                // if manual input cancels the command during the settle timer.
                self.begin_alias_change(Transition::Enter(target), from, Some(nonce), cx);
            }
            Match::Stop(reason) => {
                self.cancel_command_run();
                self.notice(tr(reason), cx);
            }
            Match::Ready if run.switch.is_some() => {
                if let Some(run) = self.command_run.take() {
                    self.dispatch_step(run, cx);
                }
            }
            Match::Ready => {
                let timer = cx.background_executor().timer(SETTLE);
                run.settle = Some(cx.spawn(async move |this, cx| {
                    timer.await;
                    let _ = this.update(cx, |view, cx| {
                        if let Some(run) = view.command_run.take() {
                            view.dispatch_step(run, cx);
                        }
                    });
                }));
            }
        }
    }

    fn dispatch_step(&mut self, mut run: CommandRun, cx: &mut Context<Self>) {
        cx.notify();
        if self.status != TerminalSessionStatus::Active || self.engine.is_alt_screen() {
            return;
        }
        if Instant::now() >= run.deadline {
            if run.switch.is_some() {
                let _ = self.transport.write(b"\x03");
                self.notice(tr(switch_user::TIMEOUT), cx);
            } else {
                self.notice(tr(TIMED_OUT), cx);
            }
            return;
        }
        let Some(mut step) = run.remaining.pop_front() else {
            return;
        };
        if run.plain {
            self.run_command_snippet(&step.send, cx);
            // Automated login and directory changes use the normal paste path.
            // Disarm its submit before the shell echoes anything back.
            self.command_history.forget();
            return;
        }
        self.engine.reset_scroll();
        self.drag_anchor = None;
        self.selection = None;
        // Passwords must bypass bracketed paste and all command capture paths.
        // Write the response and Enter together, preserving spaces verbatim.
        let change = if !step.secret && run.switch.is_none() {
            syntax::transition(&step.send)
        } else {
            None
        };
        step.send.push('\r');
        self.terminal_input_generation = self.terminal_input_generation.wrapping_add(1);
        if self.transport.write(step.send.as_bytes()).is_err() {
            self.notice(tr("发送失败，快捷命令已停止"), cx);
        } else {
            if let Some(change) = change {
                self.begin_alias_change(change, self.alias_prompt_user(), None, cx);
            }
            if !run.remaining.is_empty() || run.switch.is_some() {
                self.wait_for_step(run, cx);
            }
        }
    }

    pub(super) fn render_command_status(
        &self,
        theme: &KunTheme,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let Some(run) = self.command_run.as_ref() else {
            let result = self.switch_feedback.as_ref()?;
            let color = if result.success {
                theme.accent_text()
            } else {
                theme.error_text()
            };
            return Some(
                div()
                    .absolute()
                    .top(px(8.))
                    .right(px(18.))
                    .max_w(gpui_kit::relative(0.9))
                    .px(px(10.))
                    .py(px(7.))
                    .rounded(px(7.))
                    .bg(theme.surface)
                    .border_1()
                    .border_color(color.opacity(0.4))
                    .text_xs()
                    .text_color(color)
                    .child(format!("{} · {}", tr(result.label), result.account))
                    .into_any_element(),
            );
        };
        let step = run.total - run.remaining.len() + 1;
        let label = if let Some(switch) = &run.switch {
            format!(
                "{} {}…",
                tr(if switch.awaiting_reader() {
                    "正在切换到"
                } else {
                    "正在验证用户"
                }),
                switch.target
            )
        } else if run.remaining[0].secret {
            tr("等待密码提示").to_owned()
        } else if self.awaiting_login_prompt() {
            tr("等待登录提示符").to_owned()
        } else {
            tr("等待提示").to_owned()
        };
        Some(
            div()
                .absolute()
                .top(px(8.))
                .right(px(18.))
                .occlude()
                .flex()
                .items_center()
                .gap(px(6.))
                .pl(px(9.))
                .pr(px(3.))
                .py(px(3.))
                .rounded(px(7.))
                .bg(theme.surface)
                .border_1()
                .border_color(theme.line)
                .text_xs()
                .text_color(theme.secondary_text())
                .child(if run.switch.is_some() {
                    label
                } else {
                    format!("{label} · {step}/{}", run.total)
                })
                .child(
                    micro_button("cancel-quick-command", tr("取消 · Esc")).on_click(cx.listener(
                        |view, _, _, cx| {
                            view.cancel_command_with_feedback(cx);
                            cx.notify();
                        },
                    )),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests;
