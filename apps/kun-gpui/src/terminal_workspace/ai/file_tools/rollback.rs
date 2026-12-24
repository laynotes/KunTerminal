//! The only way to restore a backup is a user click followed by review.
//! Receipts never enter tool schemas, chat history sent to the model or logs.
use std::time::Instant;

use gpui_kit::base::{SelectableText, TestSupportExt};
use gpui_kit::component::{Disableable, button::ButtonVariants};
use gpui_kit::{AnyElement, SharedString, div, prelude::*, px};
use kun_core::ai::{
    AiExecutionChannel, AiFileRollback, AiPolicyMode, AiRollbackPreview, start_apply_file_rollback,
    start_file_rollback_preview,
};

use super::super::model::{ToolRunState, Turn, TurnStatus, TurnStep};
use super::*;
use crate::theme::KunTheme;
use crate::views::controls::small_icon_button;
use gpui_kit::assets::IconName;

#[derive(Clone, Debug)]
pub(in crate::terminal_workspace::ai) struct Rollback {
    id: Uuid,
    receipt: AiFileRollback,
    state: State,
}

#[derive(Clone, Debug)]
enum State {
    Idle,
    Failed(String),
    Ready(Uuid, AiRollbackPreview),
    Restored(String),
}

impl Rollback {
    pub(in crate::terminal_workspace::ai) fn new(id: Uuid, receipt: AiFileRollback) -> Self {
        Self {
            id,
            receipt,
            state: State::Idle,
        }
    }
}

pub(in crate::terminal_workspace::ai) struct RollbackJob {
    pub(in crate::terminal_workspace::ai) scope: String,
    turn: Uuid,
    item: Uuid,
    applying: bool,
    cancel: Arc<AtomicBool>,
}

impl Drop for RollbackJob {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

async fn execute(
    receipt: &AiFileRollback,
    reviewed: Option<AiRollbackPreview>,
    cancel: Arc<AtomicBool>,
) -> Result<State, String> {
    match reviewed {
        Some(preview) => {
            let saved = start_apply_file_rollback(preview, cancel)
                .map_err(|err| err.to_string())?
                .await
                .map_err(|_| "回滚结果未知，请先核对远端文件。".to_owned())??;
            Ok(State::Restored(saved))
        }
        None => {
            let preview = start_file_rollback_preview(receipt.clone(), cancel)
                .map_err(|err| err.to_string())?
                .await
                .map_err(|_| "读取原文件失败，无法应用修改。".to_owned())??;
            Ok(State::Ready(Uuid::new_v4(), preview))
        }
    }
}

impl AiPanel {
    // Stopping a task and opening a fresh chat may race the server's final
    // rename. Keep its acknowledged write and rollback on the original turn.
    fn update_write_turn(&mut self, scope: &str, id: Uuid, apply: impl FnOnce(&mut Turn)) {
        if let Some(turn) = self.find_turn_mut(scope, id) {
            apply(turn);
        } else if let Some(turn) = self
            .copilot
            .archives
            .get_mut(scope)
            .into_iter()
            .flatten()
            .flat_map(|chat| chat.turns.iter_mut())
            .find(|turn| turn.id == id)
        {
            apply(turn);
        }
    }

    pub(in crate::terminal_workspace::ai) fn acknowledge_late_write(
        &mut self,
        scope: &str,
        turn_id: Uuid,
        trace: Uuid,
        result: &kun_core::ai::AiToolResult,
        cx: &mut Context<Self>,
    ) {
        self.update_write_turn(scope, turn_id, |turn| {
            if let Some(TurnStep::Tool(run)) = turn
                .steps
                .iter_mut()
                .find(|step| matches!(step, TurnStep::Tool(run) if run.id == trace))
            {
                run.state = ToolRunState::Succeeded;
                run.exit_code = result.exit_code;
                run.switched_user = result.switched_user.clone();
                run.duration_ms = Some(result.duration_ms);
                run.output = kun_core::ai::redact(&result.output);
                run.backup_path = result.backup_path.clone();
            }
            if let Some(receipt) = &result.rollback
                && !turn.rollbacks.iter().any(|item| item.id == trace)
            {
                turn.rollbacks.push(Rollback::new(trace, receipt.clone()));
            }
        });
        self.checkpoint_late_write(scope, turn_id, cx);
        cx.notify();
    }

    pub(in crate::terminal_workspace::ai) fn cancel_rollback(
        &self,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(job) = self
            .copilot
            .rollback_job
            .as_ref()
            .filter(|job| job.scope == self.copilot.active_scope)
        else {
            return false;
        };
        // Keep tracking a rename already in progress. Its acknowledgement
        // still has to reach the audit log and any open editor.
        job.cancel.store(true, Ordering::Release);
        cx.notify();
        true
    }

    fn rollback_access(
        &self,
        turn: &Turn,
        receipt: &AiFileRollback,
        cx: &App,
    ) -> Result<(), String> {
        let id = receipt.connection_id();
        if self.copilot.policy_mode == AiPolicyMode::ReadOnly
            || self.copilot.channel != AiExecutionChannel::BackgroundSsh
        {
            return Err(tr("请在后台 SSH 通道中选择代理模式后回滚。").into());
        }
        if self.host.connection_id.as_deref() != Some(id) || turn.file_target != self.host.files {
            return Err(tr("连接或文件身份已变化，请切回原会话后继续。").into());
        }
        if self
            .app
            .read_with(cx, |app, cx| {
                app.ide_ai_write_conflict(id, receipt.path(), cx)
                    || app.ide_ai_write_conflict(id, receipt.backup_path(), cx)
            })
            .unwrap_or(true)
        {
            return Err(tr("此文件有未保存的编辑或正在保存，请先处理再批准。").into());
        }
        let config = ConfigStore::default_store().load_readonly();
        let mut check = ActiveExecution::new(
            (&self.copilot).into(),
            turn.id,
            Some(id.into()),
            self.host.title.clone(),
            self.host.production,
            available_switch_actions(&config, id),
            None,
        );
        check.file_target = turn.file_target.clone();
        self.check_file_access(&check, &receipt.read_call(), cx)
    }

    fn rollback_click(
        &mut self,
        turn_id: Uuid,
        item_id: Uuid,
        approval: Option<Uuid>,
        cx: &mut Context<Self>,
    ) {
        if self.copilot.rollback_job.is_some() || self.queue_busy() {
            return;
        }
        let Some(turn) = self
            .copilot
            .turns
            .iter()
            .find(|t| t.id == turn_id && t.status != TurnStatus::Paused)
        else {
            return;
        };
        let Some(item) = turn.rollbacks.iter().find(|r| r.id == item_id) else {
            return;
        };
        // A stale "confirm" callback must not consume a newer preview.
        let reviewed = match (&item.state, approval) {
            (State::Idle | State::Failed(_), None) => None,
            (State::Ready(id, preview), Some(clicked)) if *id == clicked => Some(preview.clone()),
            _ => return,
        };
        let receipt = item.receipt.clone();
        if let Err(error) = self.rollback_access(turn, &receipt, cx) {
            self.copilot.error = Some(ai_error(error, cx));
            cx.notify();
            return;
        }
        let scope = self.copilot.active_scope.clone();
        let host = self.host.title.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let applying = reviewed.is_some();
        if let Some(turn) = self.find_turn_mut(&scope, turn_id)
            && let Some(item) = turn.rollbacks.iter_mut().find(|r| r.id == item_id)
        {
            item.state = State::Idle;
        }
        self.copilot.rollback_job = Some(RollbackJob {
            scope: scope.clone(),
            turn: turn_id,
            item: item_id,
            applying,
            cancel: cancel.clone(),
        });
        self.copilot.error = None;
        let store = Self::audit_store(cx);
        let (client, model) = Self::audit_caller(cx);
        let started = Instant::now();
        cx.spawn(async move |panel, cx| {
            let result = execute(&receipt, reviewed, cancel.clone()).await;
            let operation = if applying {
                "restore"
            } else {
                "preview restore"
            };
            let command = format!(
                "{operation} {} <- {}",
                receipt.path(),
                receipt.backup_path()
            );
            let written = matches!(result, Ok(State::Restored(_)));
            // Never put the restore Diff or raw contents in the audit log.
            Self::record_tool_audit(
                &store,
                turn_id,
                &host,
                &command,
                "",
                result.is_ok(),
                cancel.load(Ordering::Acquire),
                receipt
                    .read_call()
                    .switch_action_id()
                    .map(|_| receipt.user()),
                started.elapsed().as_millis() as u64,
                client,
                model,
            );
            let _ = panel.update(cx, |panel, cx| {
                if written {
                    cx.emit(PanelEvent::FileWritten {
                        connection_id: receipt.connection_id().into(),
                        switch_action_id: receipt.read_call().switch_action_id().map(str::to_owned),
                        path: receipt.path().into(),
                    });
                }
                if panel
                    .copilot
                    .rollback_job
                    .as_ref()
                    .is_none_or(|job| !Arc::ptr_eq(&job.cancel, &cancel))
                {
                    return;
                }
                let cancelled = cancel.load(Ordering::Acquire);
                panel.copilot.rollback_job = None;
                panel.update_write_turn(&scope, turn_id, |turn| {
                    let Some(item) = turn.rollbacks.iter_mut().find(|r| r.id == item_id) else {
                        return;
                    };
                    item.state = match result {
                        Ok(State::Ready(..)) if cancelled => State::Idle,
                        Ok(state) => state,
                        Err(message) => State::Failed(message),
                    };
                });
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(in crate::terminal_workspace::ai) fn render_rollbacks(
        &self,
        turn: &Turn,
        theme: &KunTheme,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let turn_id = turn.id;
        let busy = self.copilot.rollback_job.is_some()
            || self.queue_busy()
            || turn.status == TurnStatus::Paused;
        turn.rollbacks
            .iter()
            .map(|item| {
                let id = item.id;
                let receipt = &item.receipt;
                let job = self
                    .copilot
                    .rollback_job
                    .as_ref()
                    .filter(|job| job.item == id && job.turn == turn_id);
                let state = if let Some(job) = job {
                    CardState::Working(if job.cancel.load(Ordering::Acquire) {
                        tr("正在取消…")
                    } else if job.applying {
                        tr("正在备份当前版本并回滚…")
                    } else {
                        tr("正在核对当前文件和备份…")
                    })
                } else {
                    match &item.state {
                        State::Idle => CardState::Start(None),
                        State::Failed(reason) => CardState::Start(Some(reason)),
                        State::Ready(nonce, preview) => CardState::Review(*nonce, preview.diff()),
                        State::Restored(saved) => CardState::Restored(saved),
                    }
                };
                let card = RestoreCard {
                    id,
                    state,
                    busy,
                    user: receipt.user(),
                    path: receipt.path(),
                    backup: receipt.backup_path(),
                };
                let panel = cx.weak_entity();
                card.render(theme, move |action, cx| {
                    let _ = panel.update(cx, |panel, cx| match action {
                        Action::Cancel(nonce) => {
                            if let Some(item) = panel
                                .copilot
                                .turns
                                .iter_mut()
                                .find(|t| t.id == turn_id)
                                .and_then(|turn| turn.rollbacks.iter_mut().find(|r| r.id == id))
                                && matches!(&item.state, State::Ready(n,_) if *n == nonce)
                            {
                                item.state = State::Idle;
                                cx.notify();
                            }
                        }
                        Action::Preview => panel.rollback_click(turn_id, id, None, cx),
                        Action::Apply(nonce) => panel.rollback_click(turn_id, id, Some(nonce), cx),
                    });
                })
            })
            .collect()
    }
}

enum Action {
    Preview,
    Cancel(Uuid),
    Apply(Uuid),
}

enum CardState<'a> {
    Start(Option<&'a str>),
    Working(&'static str),
    Review(Uuid, &'a str),
    Restored(&'a str),
}

// Presentation can only request actions by nonce. Neither the paths displayed
// here nor the text of the Diff serve as authority for an actual file write.
struct RestoreCard<'a> {
    id: Uuid,
    state: CardState<'a>,
    busy: bool,
    user: &'a str,
    path: &'a str,
    backup: &'a str,
}

impl RestoreCard<'_> {
    fn render(
        self,
        theme: &KunTheme,
        dispatch: impl Fn(Action, &mut App) + Clone + 'static,
    ) -> AnyElement {
        let key = |prefix: &str| SharedString::from(format!("ai-restore-{prefix}-{}", self.id));
        let mut card = div()
            .id(key("card"))
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(6.))
            .p(px(8.))
            .rounded(px(7.))
            .border_1()
            .border_color(theme.line)
            .bg(theme.canvas)
            .text_xs()
            .text_color(theme.text)
            .child(
                div()
                    .text_color(theme.secondary_text())
                    .child(format!("{} · {}", self.user, self.path)),
            );
        match self.state {
            CardState::Working(label) => card.child(label),
            CardState::Start(error) => {
                if let Some(reason) = error {
                    card = card.child(
                        div()
                            .text_color(theme.error_text())
                            .child(crate::i18n::error(reason)),
                    );
                }
                card.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.))
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .truncate()
                                .text_color(theme.secondary_text())
                                .child(self.backup.to_owned()),
                        )
                        .child(
                            small_icon_button(key("preview"), IconName::FileClock, tr("预览回滚"))
                                .disabled(self.busy)
                                .on_click(move |_, _, cx| dispatch(Action::Preview, cx)),
                        ),
                )
            }
            CardState::Review(nonce, diff) => {
                let cancel = dispatch.clone();
                card.child(div().text_color(theme.warning_text()).child(format!(
                    "{} · {}",
                    tr("恢复此备份前会先备份当前文件"),
                    self.backup
                )))
                .child(
                    div()
                        .id(key("diff"))
                        .max_h(px(176.))
                        .overflow_y_scroll()
                        .font_family("monospace")
                        .text_size(px(11.5))
                        .child(SelectableText::new("restore-diff", diff.to_owned()))
                        .test_support(),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(6.))
                        .justify_end()
                        .child(
                            small_icon_button(key("cancel"), IconName::X, tr("取消"))
                                .ghost()
                                .on_click(move |_, _, cx| cancel(Action::Cancel(nonce), cx)),
                        )
                        .child(
                            small_icon_button(key("apply"), IconName::Undo2, tr("确认回滚"))
                                .disabled(self.busy)
                                .primary()
                                .on_click(move |_, _, cx| dispatch(Action::Apply(nonce), cx)),
                        ),
                )
            }
            CardState::Restored(saved) => card.child(
                div()
                    .text_color(theme.accent_text())
                    .child(format!("{} · {saved}", tr("已回滚，替换前的版本已备份"))),
            ),
        }
        .into_any_element()
    }
}

#[cfg(test)]
mod tests;
