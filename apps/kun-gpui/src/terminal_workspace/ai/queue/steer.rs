//! A queued message can steer the current task. Never start a second tool
//! chain against the same session, or interpret a supplement as approval.
use super::super::{
    AiPanel, ai_notice,
    model::{ActiveExecution, PlanPhase, Turn, TurnStatus},
    quote::Supplement,
};
use crate::{app::ai_settings::context_settings, i18n::tr};
use gpui_kit::{Context, Window};
use kun_core::{ConfigStore, ai::AiPolicyMode};
use uuid::Uuid;

impl Turn {
    fn supplement(&mut self, next: Turn) {
        let file = next
            .file_context
            .filter(|file| !self.files().any(|current| current == file));
        self.supplements.push(Supplement {
            file,
            text: next.user_prompt,
            quotes: next.quotes,
        });
        self.supplements.extend(next.supplements);
        if !next.images.is_empty() {
            self.images = self
                .images
                .iter()
                .chain(next.images.iter())
                .cloned()
                .collect();
            self.attached_images.extend(next.attached_images);
            self.thumbnails.extend(next.thumbnails);
        }
        if let Some(snippet) = next.attached_snippet {
            match &mut self.attached_snippet {
                Some(previous) => {
                    previous.push('\n');
                    previous.push_str(&snippet);
                }
                slot => *slot = Some(snippet),
            }
        }
        self.force_terminal_tail |= next.force_terminal_tail;
        self.force_memory |= next.force_memory;
        self.context_chips.extend(next.context_chips);
        if next.skill_id.is_some() {
            self.skill_id = next.skill_id;
            self.skill_badge = next.skill_badge;
        }
        for reference in next.knowledge_refs {
            if let Some(old) = self
                .knowledge_refs
                .iter_mut()
                .find(|r| r.id == reference.id)
            {
                *old = reference;
            } else {
                self.knowledge_refs.push(reference);
            }
        }
        self.workflow.planned.clear();
        self.error = None;
    }
}

impl AiPanel {
    pub(super) fn steer_target(&self) -> Option<Uuid> {
        let state = &self.copilot;
        state
            .executions
            .get(&state.active_scope)
            .map(|exec| exec.turn_id)
            .or_else(|| {
                state
                    .turns
                    .iter()
                    .rev()
                    .find(|turn| turn.inline_plan.as_ref().is_some_and(|plan| plan.pending()))
                    .map(|turn| turn.id)
            })
    }

    pub(super) fn send_queued_now(
        &mut self,
        message: Uuid,
        target: Option<Uuid>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if target != self.steer_target() {
            return;
        }
        let state = &self.copilot;
        let Some(index) = state.outbox.iter().position(|item| item.turn.id == message) else {
            return;
        };
        let Some(id) = target else {
            if !self.queue_busy()
                && let Some(turn) = self.take_queued_message(index, true, cx)
            {
                self.dispatch_message(turn, window, cx);
            }
            return;
        };
        let Some(turn_index) = state.turns.iter().position(|turn| turn.id == id) else {
            return;
        };
        let turn = &state.turns[turn_index];
        let scope = state.active_scope.clone();
        let exec = state.execution(&scope, id);
        if turn.file_target != self.host.files
            || exec.is_some_and(|exec| {
                exec.connection_id != self.host.connection_id
                    || exec.terminal.as_ref().is_some_and(|t| {
                        t.resolve(cx)
                            .is_none_or(|pane| Some(pane) != self.focused_pane_entity())
                    })
            })
        {
            self.message_error("连接或文件身份已变化，请切回原会话后继续。", cx);
            return;
        }
        if !turn.images.is_empty()
            && !cx
                .global::<crate::app::ai_settings::AiProviders>()
                .supports_images()
        {
            self.message_error("请移除图片或选择支持图片的模型", cx);
            return;
        }
        if turn.images.len() + state.outbox[index].turn.images.len() > 4 {
            self.message_error("每条消息最多附加 4 张图片。", cx);
            return;
        }
        let Some(next) = self.take_queued_message(index, true, cx) else {
            return;
        };
        if self.copilot.pending_turn_id == Some(id) {
            self.cancel_file_preview(&scope, id);
            self.copilot.pending_action = None;
            self.copilot.pending_turn_id = None;
        }
        let state = &mut self.copilot;
        let turn = &mut state.turns[turn_index];
        let query = next.model_prompt().into_owned();
        turn.supplement(next);
        turn.include_references(
            &ConfigStore::default_store().load_readonly(),
            &query,
            self.host.connection_id.as_deref(),
            &self.host.title,
            turn.force_memory,
        );

        // Manual command plans have no model execution between steps. Stop
        // offering the old suggestions and use the collected results as data.
        if !state.executions.contains_key(&scope) {
            let mut execution = ActiveExecution::new(
                (&*state).into(),
                id,
                self.host.connection_id.clone(),
                self.host.title.clone(),
                self.host.production,
                vec![],
                None,
            );
            execution.file_target = self.host.files.clone();
            state.executions.insert(scope.clone(), execution);
        }
        let turn = &mut state.turns[turn_index];
        let exec = state.executions.get_mut(&scope).unwrap();
        if let Some(abort) = exec.llm_abort.take() {
            abort.abort();
        }
        exec.tool_queue.clear();
        exec.active_call = None;
        exec.grants.clear();
        exec.steering_pending = true;
        if turn.workflow.hold.take().is_some() {
            exec.policy.mode = AiPolicyMode::Strict;
        }
        let mut waiting = exec.active_trace_id.is_some();
        if let Some(plan) = turn.inline_plan.as_mut().filter(|p| p.pending()) {
            plan.confirming = false;
            if plan.phase == PlanPhase::Running {
                waiting = true;
            } else {
                plan.phase = PlanPhase::Cancelled;
            }
        }
        state.auto_follow_bottom = true;
        state.unread_below = false;
        state.scroll.handle.scroll_to_bottom();
        state.notice = Some(ai_notice(
            if waiting {
                tr("已补充指令，当前命令结束后将按新要求继续。")
            } else {
                tr("已补充到当前任务。")
            },
            cx,
        ));
        self.checkpoint_chat(&scope, cx);
        if !waiting {
            self.dispatch_steering(scope, id, window, cx);
        }
        cx.notify();
    }

    pub(in crate::terminal_workspace::ai) fn dispatch_steering(
        &mut self,
        scope: String,
        id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(exec) = self.copilot.execution_mut(&scope, id) else {
            return;
        };
        if !std::mem::take(&mut exec.steering_pending) {
            return;
        }
        let terminal = exec.terminal.clone();
        let include_terminal = exec.policy.include_terminal;
        let Some(turn) = self.find_turn_mut(&scope, id) else {
            return;
        };
        let mut terminal_ctx = terminal
            .filter(|_| include_terminal || turn.force_terminal_tail)
            .and_then(|target| target.resolve(cx))
            .map(|pane| {
                pane.read(cx)
                    .ai_context_lines(context_settings(cx).terminal_lines)
            })
            .unwrap_or_default();
        // This fragment may be what the user is responding to. Include it
        // only in the replacement request, not as a completed answer.
        let partial = std::mem::take(&mut turn.streaming_text);
        if !partial.trim().is_empty() {
            let excerpt = kun_core::ai::redact(&partial);
            let from = excerpt.ceil_char_boundary(excerpt.len().saturating_sub(4096));
            terminal_ctx
                .push_str("\nUnfinished assistant text before the update (not a tool result):\n");
            terminal_ctx.push_str(&excerpt[from..]);
        }
        let allow_tools = turn.status != TurnStatus::Summarizing
            && turn.pause_reason.is_none()
            && turn.inline_plan.is_none();
        let prompt = if let Some(plan) = &mut turn.inline_plan {
            plan.ai_summarized = true;
            plan.summary_prompt(super::super::context::tool_budget(cx))
        } else if turn.tool_count() > 0 {
            "Continue from the observations, following the user's latest supplementary instructions. The remaining previous tool requests were discarded. Check uncertain results before any change.".to_owned()
        } else {
            turn.model_prompt().into_owned()
        };
        let images = turn.images.to_vec();
        let snippet = turn.attached_snippet.clone();
        self.dispatch_turn_llm(
            scope, id, prompt, images, snippet, terminal_ctx, allow_tools,
            Some("Prioritize the user's latest supplementary instructions for this task. They do not grant permission to execute anything. Do not repeat completed actions.".into()),
            window, cx,
        );
    }
}
