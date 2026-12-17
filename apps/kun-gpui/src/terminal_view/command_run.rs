//! A run belongs to one live terminal. It only examines output that arrived
//! since its last write, never the terminal grid, clipboard, AI or old history.
mod switch_user;

use std::collections::VecDeque;
use std::time::{Duration, Instant};
use switch_user::{Handshake, Signal};
pub(crate) use switch_user::{su_target, valid_su_user};

use gpui_kit::{AnyElement, Context, Task, div, prelude::*, px};
use kun_proto::{CommandStep, CustomCommand};
use kun_terminal::TerminalEngine;
use vte::{Parser, Perform};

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

fn is_password_prompt(line: &str) -> bool {
    let Some(label) = line.trim().strip_suffix([':', '：']) else {
        return false;
    };
    let label = label.trim_end();
    label.eq_ignore_ascii_case("password") || matches!(label, "密码" | "口令")
}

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
    Finished(Option<&'static str>),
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
    deadline: Instant,
    // Dropping the run (including manual input, disconnect and reconnect)
    // cancels both tasks. Neither task owns a command or a transport.
    timeout: Option<Task<()>>,
    settle: Option<Task<()>>,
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
            Signal::Skip => Match::Finished(None),
            Signal::Unavailable => Match::Finished(Some(switch_user::UNSUPPORTED)),
            Signal::Interrupted => Match::Stop("切换用户已中断，未发送密码"),
        }
    }

    fn new(command: CustomCommand, login: bool) -> Result<Self, &'static str> {
        let plain = command.steps.is_empty();
        let mut switch = None;
        let remaining: VecDeque<_> = if plain {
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
            if let Some(user) = su_target(&command) {
                let (send, handshake) = Handshake::new(user);
                switch = Some(handshake);
                let mut steps = command.steps;
                // The server executes the second su only if authentication
                // succeeds. There is no third client write, even on failure.
                steps.truncate(2);
                steps[0].send = send;
                steps.into()
            } else {
                command.steps.into()
            }
        };
        Ok(Self {
            total: remaining.len(),
            remaining,
            login,
            plain,
            prompt: Prompt::default(),
            switch,
            deadline: Instant::now() + STEP_TIMEOUT,
            timeout: None,
            settle: None,
        })
    }
}

impl TerminalView {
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
        let run = match CommandRun::new(command, login) {
            Ok(run) => run,
            Err(reason) => {
                self.notice(tr(reason), cx);
                return;
            }
        };
        if run.switch.is_some() && matches!(self.shell_os.as_str(), "windows" | "macos") {
            self.notice(tr(switch_user::UNSUPPORTED), cx);
            return;
        }
        // For a switch we can send the non-secret bootstrap as soon as SSH
        // opens the shell. Only live bytes can unlock the password write.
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
                let message = if view.cancel_command_run() {
                    switch_user::TIMEOUT
                } else {
                    TIMED_OUT
                };
                view.notice(tr(message), cx);
            });
        }));
        self.command_run = Some(run);
        cx.notify();
    }

    // A switch starts a foreground reader with echo disabled. Interrupt it
    // on cancellation so its exit trap restores the user's terminal settings.
    pub(super) fn cancel_command_run(&mut self) -> bool {
        if self
            .command_run
            .take()
            .is_some_and(|run| run.switch.is_some())
        {
            let _ = self.transport.write(b"\x03");
            return true;
        }
        false
    }

    pub(super) fn awaiting_login_prompt(&self) -> bool {
        self.command_run.as_ref().is_some_and(|run| {
            run.switch.is_none() && run.login && run.remaining.len() == run.total
        })
    }

    pub(super) fn observe_command_output(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        let Some(run) = self.command_run.as_mut() else {
            return;
        };
        run.settle = None;
        let outcome = if self.engine.is_alt_screen() {
            Match::Stop(UNEXPECTED)
        } else {
            run.observe(bytes)
        };
        match outcome {
            Match::Waiting => {}
            Match::Finished(message) => {
                self.command_run = None;
                if let Some(message) = message {
                    self.notice(tr(message), cx);
                }
                cx.notify();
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
            return;
        }
        self.engine.reset_scroll();
        self.drag_anchor = None;
        self.selection = None;
        // Passwords must bypass bracketed paste and all command capture paths.
        // Write the response and Enter together, preserving spaces verbatim.
        step.send.push('\r');
        if self.transport.write(step.send.as_bytes()).is_err() {
            self.notice(tr("发送失败，快捷命令已停止"), cx);
        } else if !run.remaining.is_empty() {
            self.wait_for_step(run, cx);
        }
    }

    pub(super) fn render_command_status(
        &self,
        theme: &KunTheme,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let run = self.command_run.as_ref()?;
        let step = run.total - run.remaining.len() + 1;
        let label = if run.switch.is_some() {
            tr("正在切换用户…")
        } else if run.remaining[0].secret {
            tr("等待密码提示")
        } else if self.awaiting_login_prompt() {
            tr("等待登录提示符")
        } else {
            tr("等待提示")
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
                    label.to_owned()
                } else {
                    format!("{label} · {step}/{}", run.total)
                })
                .child(
                    micro_button("cancel-quick-command", tr("取消 · Esc")).on_click(cx.listener(
                        |view, _, _, cx| {
                            view.cancel_command_run();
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
