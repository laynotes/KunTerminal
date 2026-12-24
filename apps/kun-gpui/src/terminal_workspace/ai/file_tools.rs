//! Identity binding and approval of IDE file operations. A read for the diff
//! is a separate privileged operation. Only a successful preview enables apply.
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui_kit::{App, Context};
use kun_core::ConfigStore;
use kun_core::ai::{
    AiFilePreview, AiToolCall, ToolApprovalDecision, available_switch_actions,
    evaluate_tool_policy, start_read_file_preview,
};
use uuid::Uuid;

use super::ide::FileTarget;
use super::model::{ActiveExecution, PendingToolAction, TurnPolicy};
use super::{AiPanel, PanelEvent, ai_error};
use crate::i18n::tr;

mod rollback;
pub(super) use rollback::{Rollback, RollbackJob};

pub(super) enum WritePreview {
    NotRequested,
    Loading,
    Ready(AiFilePreview),
    Failed(String),
}

impl WritePreview {
    pub(super) fn can_request(&self) -> bool {
        matches!(self, Self::NotRequested | Self::Failed(_))
    }

    pub(super) fn approved(self) -> Option<AiFilePreview> {
        match self {
            Self::Ready(preview) => Some(preview),
            _ => None,
        }
    }
}

pub(super) fn preview_read(call: &AiToolCall) -> Option<AiToolCall> {
    let AiToolCall::WriteFile {
        remote_path,
        switch_action_id,
        ..
    } = call
    else {
        return None;
    };
    Some(AiToolCall::ReadFile {
        remote_path: remote_path.clone(),
        max_bytes: None,
        switch_action_id: switch_action_id.clone(),
        reason: String::new(),
    })
}

pub(super) fn may_preview(
    call: &AiToolCall,
    policy: TurnPolicy,
    production: bool,
    granted: bool,
) -> bool {
    let Some(read) = preview_read(call) else {
        return false;
    };
    matches!(
        evaluate_tool_policy(
            &read,
            policy.mode,
            production && policy.guard_production,
            granted
        ),
        ToolApprovalDecision::AutoApprove
    )
}

pub(super) fn write_notification(connection: &str, call: &AiToolCall) -> Option<PanelEvent> {
    let AiToolCall::WriteFile {
        remote_path,
        switch_action_id,
        ..
    } = call
    else {
        return None;
    };
    Some(PanelEvent::FileWritten {
        connection_id: connection.to_owned(),
        switch_action_id: switch_action_id.clone(),
        path: remote_path.clone(),
    })
}

fn bind_target(call: &mut AiToolCall, target: Option<&FileTarget>) {
    if let Some(target) = target {
        call.set_file_switch_action_id(target.action.as_ref().map(|a| a.id.clone()));
    }
    if let AiToolCall::WriteFile { backup, .. } = call {
        *backup = true;
    }
}

impl AiPanel {
    pub(super) fn bind_file_identity(&self, scope: &str, turn: Uuid, call: &mut AiToolCall) {
        if call.is_file_tool()
            && let Some(exec) = self.copilot.execution(scope, turn)
        {
            bind_target(call, exec.file_target.as_ref());
        }
    }

    // Recheck live state before starting a preview and before dispatch. An
    // existing turn must never be silently redirected to another account.
    pub(super) fn check_file_access(
        &self,
        exec: &ActiveExecution,
        call: &AiToolCall,
        cx: &App,
    ) -> Result<(), String> {
        if !call.is_file_tool() {
            return Ok(());
        }
        let Some(id) = exec.connection_id.as_deref() else {
            return Err(tr("此工具需要已保存的 SSH 连接（请切换到后台 SSH 通道）。").into());
        };
        if call.switch_action_id().is_some() && !exec.policy.allow_privilege {
            return Err(tr("提权已关闭，无法使用此文件身份。").into());
        }
        let changed = || tr("文件身份或连接已更改，请重新发起请求。").to_owned();
        if let Some(target) = &exec.file_target {
            if target.temporary() {
                return Err(tr(
                    "临时 sudo 口令不提供给 AI，请切回登录用户或选择已保存的切换动作。",
                )
                .into());
            }
            let live = self
                .app
                .read_with(cx, |app, _| FileTarget::from_state(app.ide_file_state()))
                .ok()
                .flatten();
            if live.as_ref() != Some(target)
                || target.action.as_ref().map(|a| a.id.as_str()) != call.switch_action_id()
            {
                return Err(changed());
            }
            let config = ConfigStore::default_store().load_readonly();
            if !config
                .state
                .connections
                .iter()
                .any(|profile| profile.id == id && target.matches(profile))
                || target.action.as_ref().is_some_and(|action| {
                    action.target_user != target.user
                        || !available_switch_actions(&config, id).contains(action)
                })
            {
                return Err(changed());
            }
        }
        if let Some(action_id) = call.switch_action_id()
            && !exec.switches.iter().any(|action| action.id == action_id)
        {
            return Err(changed());
        }
        Ok(())
    }

    fn pending_for_scope(&mut self, scope: &str, id: Uuid) -> Option<&mut PendingToolAction> {
        let state = &mut self.copilot;
        let action = if state.active_scope == scope {
            state.pending_action.as_mut()
        } else {
            state.saved_scopes.get_mut(scope)?.pending_action.as_mut()
        };
        action.filter(|pending| pending.id == id)
    }

    pub(super) fn request_file_preview(
        &mut self,
        scope: &str,
        turn: Uuid,
        id: Uuid,
        cx: &mut Context<Self>,
    ) {
        let Some(pending) = self.pending_for_scope(scope, id) else {
            return;
        };
        if !pending.preview.can_request() || !matches!(pending.call, AiToolCall::WriteFile { .. }) {
            return;
        }
        let call = pending.call.clone();
        let host = pending.host_name.clone();
        let command = format!("preview {}", call.summary());
        let user = call.switch_action_id().and_then(|id| {
            pending
                .available_switches
                .iter()
                .find(|a| a.id == id)
                .map(|a| a.target_user.clone())
        });
        let started = std::time::Instant::now();
        let Some(exec) = self.copilot.execution(scope, turn) else {
            return;
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let job = self.check_file_access(exec, &call, cx).and_then(|_| {
            let conn = exec
                .connection_id
                .clone()
                .ok_or_else(|| tr("当前没有活跃终端会话。").to_owned())?;
            start_read_file_preview(conn, call, cancel.clone()).map_err(|err| err.to_string())
        });
        let Some(pending) = self.pending_for_scope(scope, id) else {
            return;
        };
        let job = match job {
            Ok(job) => job,
            Err(error) => {
                pending.preview = WritePreview::Failed(error);
                cx.notify();
                return;
            }
        };
        pending.preview = WritePreview::Loading;
        if let Some(exec) = self.copilot.execution_mut(scope, turn) {
            exec.tool_cancel = Some(cancel);
            exec.tool_abort = Some(job.abort_handle());
        }
        let store = Self::audit_store(cx);
        let (client, model) = Self::audit_caller(cx);
        let scope = scope.to_owned();
        cx.spawn(async move |this, cx| {
            let result = match job.await {
                Ok(Ok(preview)) => WritePreview::Ready(preview),
                Ok(Err(err)) => WritePreview::Failed(err),
                Err(_) => WritePreview::Failed(tr("读取原文件失败，无法应用修改。").to_owned()),
            };
            // Keep file contents and the proposed diff out of the audit log.
            Self::record_tool_audit(
                &store,
                turn,
                &host,
                &command,
                "",
                matches!(result, WritePreview::Ready(_)),
                false,
                user.as_deref(),
                started.elapsed().as_millis() as u64,
                client,
                model,
            );
            let _ = this.update(cx, |panel, cx| {
                if let Some(pending) = panel.pending_for_scope(&scope, id) {
                    pending.preview = result;
                    if let Some(exec) = panel.copilot.execution_mut(&scope, turn) {
                        exec.tool_cancel = None;
                        exec.tool_abort = None;
                    }
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn cancel_file_preview(&mut self, scope: &str, turn: Uuid) {
        if let Some(exec) = self.copilot.execution_mut(scope, turn) {
            if let Some(cancel) = exec.tool_cancel.take() {
                cancel.store(true, Ordering::Release);
            }
            if let Some(abort) = exec.tool_abort.take() {
                abort.abort();
            }
        }
    }

    pub(super) fn can_apply_pending(&mut self, id: Uuid, cx: &mut Context<Self>) -> bool {
        let Some(action) = self.copilot.pending_action.as_ref().filter(|a| a.id == id) else {
            return false;
        };
        let AiToolCall::WriteFile { remote_path, .. } = &action.call else {
            return true;
        };
        if !matches!(action.preview, WritePreview::Ready(_)) {
            return false;
        }
        let Some(conn) = action.connection_id.as_ref() else {
            return false;
        };
        if self
            .app
            .read_with(cx, |app, cx| {
                app.ide_ai_write_conflict(conn, remote_path, cx)
            })
            .unwrap_or(true)
        {
            self.copilot.error = Some(ai_error(
                tr("此文件有未保存的编辑或正在保存，请先处理再批准。"),
                cx,
            ));
            cx.notify();
            return false;
        }
        true
    }
}

#[cfg(test)]
mod tests;
