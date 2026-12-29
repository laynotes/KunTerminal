//! Per-turn plan and execution state. Future titles are display text only.
//! An authorized tool request still travels through the normal policy gates.
#[cfg(test)]
mod tests;
pub(super) mod view;

use super::{
    AiPanel,
    model::{ToolRunState, TurnStatus, TurnStep},
};
use crate::i18n::tr;
use gpui_kit::{App, Context, Window};
use kun_core::ai::{AiCommandProgress, AiCommandStage, AiExecutionChannel, AiToolCall, redact};
use std::time::Duration;
use uuid::Uuid;

#[derive(Default, Clone, Debug)]
pub(super) struct Workflow {
    pub login: String,
    pub planned: Vec<String>,
    pub show_all: bool,
    pub pause_requested: bool,
    pub hold: Option<Hold>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Hold {
    Paused,
    Unknown,
    Failed,
    Denied,
}

impl Hold {
    fn hint(self) -> &'static str {
        match self {
            Self::Paused => tr("已暂停，未开始下一步。"),
            Self::Unknown => tr("执行结果未知。请先核实远端状态，避免重复执行。"),
            Self::Failed => tr("变更失败，后续操作已暂停。请先核实当前状态。"),
            Self::Denied => tr("已拒绝执行，后续操作已暂停。"),
        }
    }
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(super) struct RunInfo {
    pub login: String,
    pub account: Option<String>,
    pub path: Option<String>,
    pub pty: bool,
    pub local_bg: bool,
    pub cwd_fallback: bool,
    pub approved: bool,
    pub task_authorized: bool,
    pub read_only: bool,
    #[serde(skip)]
    pub diagnostic_script: bool,
    #[serde(skip)]
    pub ordinary_script: bool,
    /// Rejected locally before any remote command was dispatched.
    #[serde(skip)]
    pub preflight: bool,
    #[serde(skip)]
    pub live: String,
    #[serde(skip)]
    pub stage: Option<AiCommandStage>,
    #[serde(skip)]
    pub hint: Option<&'static str>,
}

impl RunInfo {
    pub(super) fn caption(&self) -> String {
        let mut fields = vec![
            if self.pty {
                tr("当前终端")
            } else if self.local_bg {
                tr("后台本地")
            } else {
                tr("后台 SSH")
            }
            .to_owned(),
        ];
        if !self.login.is_empty() {
            fields.push(format!("{} {}", tr("登录"), self.login));
        }
        if let Some(account) = &self.account {
            if account != &self.login || self.pty || self.path.is_some() {
                fields.push(format!(
                    "{} {account}",
                    if self.pty {
                        tr("终端报告")
                    } else {
                        tr("目标用户")
                    }
                ));
            }
        } else if self.pty {
            fields.push(tr("终端用户未报告").into());
        }
        if let Some(path) = &self.path {
            if self.local_bg {
                let label = if self.cwd_fallback {
                    tr("终端目录不可用，使用默认目录")
                } else {
                    tr("执行目录")
                };
                fields.push(format!("{label} {path}"));
            } else {
                fields.push(path.clone());
            }
        }
        fields.join(" · ")
    }

    pub(super) fn failed(&mut self, output: &str, transport_error: bool) -> Option<Hold> {
        const TIMEOUT_MSG: &str = "后台命令执行超时，已终止。";
        const OUTPUT_CAP_MSG: &str = "后台命令输出超过上限，已终止。";

        let timed_out = transport_error
            && (output == TIMEOUT_MSG
                || output
                    .strip_prefix(TIMEOUT_MSG)
                    .is_some_and(|rest| rest.starts_with('\n')));
        let output_capped = transport_error
            && (output == OUTPUT_CAP_MSG
                || output
                    .strip_prefix(OUTPUT_CAP_MSG)
                    .is_some_and(|rest| rest.starts_with('\n')));
        self.hint = Some(if timed_out {
            "后台命令超过 120 秒，已停止该命令。"
        } else if output_capped {
            "命令输出过大，已停止读取；请缩小查询范围。"
        } else {
            failure_hint(output)
        });
        let bounded_stop = timed_out || output_capped;
        // A diagnostic or ordinary script can report no matches with exit 1 or hit
        // the bounded scan timeout. This affects recovery only, never authorization.
        if self.read_only
            || self.preflight
            || ((self.diagnostic_script || self.ordinary_script)
                && (!transport_error || bounded_stop)
                && !output.contains("ACTION_RESULT_UNKNOWN"))
        {
            None
        } else if transport_error || output.contains("ACTION_RESULT_UNKNOWN") {
            Some(Hold::Unknown)
        } else {
            Some(Hold::Failed)
        }
    }
}

fn failure_hint(output: &str) -> &'static str {
    let lower = output.to_ascii_lowercase();
    if lower.contains("permission denied")
        || lower.contains("access denied")
        || lower.contains("权限")
    {
        "请核对执行用户、文件权限和已保存的切换动作。"
    } else if lower.contains("parse error near") || lower.contains("syntax error") {
        "命令有语法错误，请检查换行、引号和语句分隔符。"
    } else if lower.contains("command not found") || lower.contains("not installed") {
        "请检查命令是否已安装以及 PATH 设置。"
    } else if lower.contains("no such file") || lower.contains("不存在") {
        "请核对路径、工作目录和当前用户。"
    } else if lower.contains("timeout")
        || lower.contains("timed out")
        || lower.contains("超时")
        || lower.contains("ssh_failed")
        || lower.contains("action_result_unknown")
        || lower.contains("连接已关闭")
    {
        "请检查连接、远端进程和目标文件后再决定是否重试。"
    } else {
        "请检查退出码和命令输出。"
    }
}

impl AiPanel {
    pub(super) fn describe_run(
        &mut self,
        scope: &str,
        turn_id: Uuid,
        call: &AiToolCall,
        approved: bool,
        cx: &App,
    ) -> RunInfo {
        let Some(turn) = self.find_turn_mut(scope, turn_id) else {
            return RunInfo::default();
        };
        let login = turn.workflow.login.clone();
        let pty = turn.channel == AiExecutionChannel::ForegroundPty;
        let mut info = self.account_info(
            scope,
            turn_id,
            login,
            pty,
            call.switch_action_id(),
            approved,
            call.is_read_only(),
            cx,
        );
        info.diagnostic_script = matches!(
            call,
            AiToolCall::ExecCommand { command, .. } if kun_core::ai::is_diagnostic_script(command)
        );
        info.ordinary_script = matches!(call, AiToolCall::ExecCommand { command, switch_action_id: None, .. }
            if !kun_core::ai::dangerous_command(command))
            && !self
                .copilot
                .execution(scope, turn_id)
                .is_some_and(|exec| exec.production);
        info
    }

    #[allow(clippy::too_many_arguments)]
    fn account_info(
        &self,
        scope: &str,
        id: Uuid,
        login: String,
        pty: bool,
        switch_id: Option<&str>,
        approved: bool,
        read_only: bool,
        cx: &App,
    ) -> RunInfo {
        let exec = self.copilot.execution(scope, id);
        let local_cwd = exec.and_then(|e| e.local_cwd.as_ref());
        let switch = switch_id.and_then(|id| exec?.switches.iter().find(|s| s.id == id));
        let account = if pty {
            exec.and_then(|e| e.terminal.as_ref())
                .and_then(|t| t.resolve(cx))
                .and_then(|p| p.read(cx).reported_user().map(redact))
        } else {
            switch.map(|s| redact(&s.target_user))
        };
        RunInfo {
            login: redact(&login),
            account,
            path: local_cwd
                .map(|cwd| redact(&cwd.path.to_string_lossy()))
                .or_else(|| switch.map(|s| redact(&s.strategy_display))),
            local_bg: local_cwd.is_some(),
            cwd_fallback: local_cwd.is_some_and(|cwd| cwd.fallback),
            pty,
            approved,
            read_only,
            ..Default::default()
        }
    }

    pub(super) fn pending_identity(&self, turn_id: Uuid, cx: &App) -> Option<String> {
        let turn = self.copilot.turns.iter().find(|t| t.id == turn_id)?;
        let pending = self.copilot.pending_action.as_ref()?;
        let info = self.account_info(
            &self.copilot.active_scope,
            turn_id,
            turn.workflow.login.clone(),
            turn.channel == AiExecutionChannel::ForegroundPty,
            pending.selected_switch_id.as_deref(),
            false,
            pending.call.is_read_only(),
            cx,
        );
        Some(info.caption())
    }

    pub(super) fn watch_tool_output(
        &self,
        scope: String,
        id: Uuid,
        trace: Uuid,
        preview: AiCommandProgress,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(200))
                    .await;
                let active = this.update(cx, |panel, cx| {
                    let Some(exec) = panel
                        .copilot
                        .execution(&scope, id)
                        .filter(|exec| exec.active_trace_id == Some(trace))
                    else {
                        return false;
                    };
                    let (output, stage) = if exec.pty_running {
                        (
                            exec.terminal
                                .as_ref()
                                .and_then(|target| target.resolve(cx))
                                .and_then(|p| p.read(cx).live_ai_output()),
                            None,
                        )
                    } else {
                        (preview.take(), preview.stage())
                    };
                    if let Some(turn) = panel.find_turn_mut(&scope, id)
                        && let Some(TurnStep::Tool(run)) = turn.steps.last_mut()
                        && run.id == trace
                        && run.state == ToolRunState::Running
                    {
                        if let Some(value) = output {
                            run.info.live = value;
                        }
                        if stage.is_some() {
                            run.info.stage = stage;
                        }
                    }
                    if panel.copilot.active_scope == scope {
                        cx.notify();
                    }
                    true
                });
                if !matches!(active, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    pub(super) fn pause_at_boundary(
        &mut self,
        scope: &str,
        id: Uuid,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(turn) = self.find_turn_mut(scope, id) else {
            return true;
        };
        if turn.workflow.pause_requested {
            turn.workflow.pause_requested = false;
            turn.workflow.hold.get_or_insert(Hold::Paused);
        }
        if turn.workflow.hold.is_none() {
            return false;
        }
        turn.status = TurnStatus::Paused;
        turn.process_expanded = true;
        self.checkpoint_chat(scope, cx);
        cx.notify();
        true
    }

    pub(super) fn stop_dependent_steps(&mut self, scope: &str, id: Uuid, hold: Option<Hold>) {
        let review_changes = hold.is_none() && self.find_turn_mut(scope, id).is_some_and(|turn|
            matches!(turn.steps.last(), Some(super::model::TurnStep::Tool(run)) if !run.info.read_only && !run.info.preflight));
        if let Some(exec) = self.copilot.execution_mut(scope, id) {
            // Don't run the rest of a tool batch after a prerequisite failed.
            exec.tool_queue.clear();
            if hold.is_some() {
                exec.advance_queue = false;
            }
            // Drop session grants after unverified failures, but keep the
            // policy mode the user explicitly chose.
            if hold.is_some() || review_changes {
                exec.grants.clear();
            }
        }
        if let Some(turn) = self.find_turn_mut(scope, id) {
            turn.workflow.hold = hold;
            turn.workflow.planned.clear();
        }
    }

    fn skip_next_tool(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        let scope = self.copilot.active_scope.clone();
        if !self
            .copilot
            .turns
            .iter()
            .any(|turn| turn.id == id && turn.workflow.hold == Some(Hold::Paused))
        {
            return;
        }
        let Some(exec) = self.copilot.execution_mut(&scope, id) else {
            return;
        };
        let Some(skipped) = exec.tool_queue.pop_front() else {
            return;
        };
        let Some(turn) = self.find_turn_mut(&scope, id) else {
            return;
        };
        turn.steps.push(TurnStep::Tool(super::model::ToolRun {
            id: Uuid::new_v4(),
            native_call: skipped.native,
            info: Default::default(),
            tool_name: skipped.call.name().into(),
            title: format!(
                "{} · {}",
                tr("已跳过"),
                redact(&skipped.call.display_title())
            ),
            command_or_target: redact(&skipped.call.summary()),
            switched_user: None,
            state: ToolRunState::Rejected,
            started_at: None,
            exit_code: None,
            duration_ms: None,
            output: tr("用户已跳过此步骤。").to_owned(),
            backup_path: None,
            expanded: false,
            compacted: false,
        }));
        self.stop_dependent_steps(&scope, id, Some(Hold::Denied));
        self.resume_workflow(id, false, window, cx);
    }

    fn resume_workflow(
        &mut self,
        id: Uuid,
        summary_only: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let scope = self.copilot.active_scope.clone();
        if self.copilot.execution(&scope, id).is_none() {
            return;
        }
        let Some(turn) = self
            .find_turn_mut(&scope, id)
            .filter(|t| t.status == TurnStatus::Paused)
        else {
            return;
        };
        let Some(reason) = turn.workflow.hold.take() else {
            return;
        };
        turn.status = TurnStatus::Thinking;
        if reason == Hold::Paused && !summary_only {
            self.run_next_queued_tool(scope, id, window, cx);
            return;
        }
        turn.workflow.planned.clear();
        if let Some(exec) = self.copilot.execution_mut(&scope, id) {
            exec.tool_queue.clear();
            exec.grants.clear();
            exec.advance_queue = false;
        }
        let prompt = if summary_only {
            "Summarize the observed results and unfinished steps. Never claim a cancelled, skipped or unverified operation succeeded. Do not use tools."
        } else {
            "Replan from the existing results. Verify the remote state with read-only checks first. Never replay a change or work around a denied operation."
        };
        self.dispatch_turn_llm(
            scope,
            id,
            prompt.into(),
            vec![],
            None,
            String::new(),
            !summary_only,
            None,
            window,
            cx,
        );
    }
}
