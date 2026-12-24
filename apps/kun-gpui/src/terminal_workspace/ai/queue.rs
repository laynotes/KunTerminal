//! Unsent messages live with the originating conversation, outside the LLM history.
use super::{
    AiPanel, ai_error, ai_notice,
    model::{Turn, TurnPolicy},
};
use crate::{
    app::ai_settings::AiProviders,
    i18n::tr,
    theme::KunTheme,
    views::controls::{micro_button, small_icon_button},
};
use gpui_kit::{
    AnyElement, App, Context, Window, assets::IconName, base::TestSupportExt, div, prelude::*, px,
};
use kun_proto::AIProviderSettings;
use std::collections::VecDeque;
use uuid::Uuid;

pub(super) type Outbox = VecDeque<QueuedMessage>;

#[derive(Clone)]
pub(super) struct QueuedMessage {
    turn: Turn,
    // The global catalog is already redacted. Never capture a decrypted provider.
    provider: AIProviderSettings,
    policy: TurnPolicy,
    include_memory: bool,
    session: Option<(String, String)>,
}

impl Turn {
    fn copy_question(&self) -> Self {
        let mut copy = Self::new_user_turn(
            self.user_prompt.clone(),
            self.attached_snippet.clone(),
            self.attached_images.clone(),
            self.skill_id.clone(),
            self.skill_badge.clone(),
            self.context_chips.clone(),
            self.channel,
        );
        copy.images = self.images.clone();
        copy.file_context = self.file_context.clone();
        copy.file_target = self.file_target.clone();
        copy.force_terminal_tail = self.force_terminal_tail;
        copy.force_memory = self.force_memory;
        copy.knowledge_refs = self.knowledge_refs.clone();
        copy
    }
}

impl AiPanel {
    pub(super) fn queue_busy(&self) -> bool {
        self.copilot.is_active_turn_running()
            || self.copilot.pending_action.is_some()
            || self.copilot.has_pending_plan()
    }

    fn queue_session(&self, cx: &App) -> Option<(String, String)> {
        self.focused_pane_entity().map(|pane| {
            let pane = pane.read(cx);
            (pane.pane_id.clone(), pane.session_id.clone())
        })
    }

    fn message_error(&mut self, msg: &'static str, cx: &mut Context<Self>) {
        self.copilot.error = Some(ai_error(tr(msg), cx));
        cx.notify();
    }

    pub(super) fn can_submit_message(&mut self, images: bool, cx: &mut Context<Self>) -> bool {
        let providers = cx.global::<AiProviders>();
        if providers.saving || providers.local_unavailable() {
            self.message_error("请先选择可用的 AI 模型。", cx);
        } else if images && !providers.supports_images() {
            self.message_error("请移除图片或选择支持图片的模型", cx);
        } else {
            return true;
        }
        false
    }

    pub(super) fn submit_message(
        &mut self,
        turn: Turn,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.queue_busy() || !self.copilot.outbox.is_empty() {
            let entry = QueuedMessage {
                turn,
                provider: super::route::effective_provider(
                    cx.global::<AiProviders>().current.clone(),
                    cx,
                ),
                policy: (&self.copilot).into(),
                include_memory: self.copilot.include_memory,
                session: self.queue_session(cx),
            };
            // Bind auto-advance to this execution only. Stopping, retrying,
            // restoring a chat or changing scopes must not revive a paused queue.
            if self.copilot.outbox.is_empty()
                && let Some(active) = self.copilot.executions.get_mut(&self.copilot.active_scope)
            {
                active.advance_queue = true;
            }
            self.copilot.outbox.push_back(entry);
            cx.notify();
        } else {
            self.dispatch_message(turn, window, cx);
        }
    }

    fn dispatch_message(&mut self, mut turn: Turn, window: &mut Window, cx: &mut Context<Self>) {
        turn.sent_at = jiff::ZonedDateTime::now().strftime("%H:%M").to_string();
        let id = turn.id;
        let prompt = turn.user_prompt.clone();
        let snippet = turn.attached_snippet.clone();
        let images = turn.images.to_vec();
        let (tail, memory) = (turn.force_terminal_tail, turn.force_memory);
        self.copilot.turns.push(turn);
        self.copilot.auto_follow_bottom = true;
        self.copilot.unread_below = false;
        self.copilot.scroll.handle.scroll_to_bottom();
        self.start_turn_execution(
            self.copilot.active_scope.clone(),
            id,
            prompt,
            images,
            snippet,
            tail,
            memory,
            true,
            None,
            window,
            cx,
        );
        if let Some(active) = self.copilot.executions.get_mut(&self.copilot.active_scope) {
            active.advance_queue = !self.copilot.outbox.is_empty();
        }
    }

    fn queued_message_ready(
        &self,
        entry: &QueuedMessage,
        manual: bool,
        cx: &App,
    ) -> Result<(), &'static str> {
        if entry.session != self.queue_session(cx) || entry.turn.file_target != self.host.files {
            return Err("连接或文件身份已变化，请切回原会话后继续。");
        }
        if !manual
            && (entry.provider
                != super::route::effective_provider(cx.global::<AiProviders>().current.clone(), cx)
                || entry.policy != (&self.copilot).into()
                || entry.include_memory != self.copilot.include_memory
                || entry.turn.channel != self.copilot.channel)
        {
            return Err("模型或执行设置已更改，请确认后继续发送。");
        }
        Ok(())
    }

    pub(super) fn send_next_queued(
        &mut self,
        manual: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(turn) = self.next_queued_message(manual, cx) {
            self.dispatch_message(turn, window, cx);
        }
    }

    fn next_queued_message(&mut self, manual: bool, cx: &mut Context<Self>) -> Option<Turn> {
        if self.queue_busy() {
            return None;
        }
        let entry = self.copilot.outbox.front()?;
        if let Err(msg) = self.queued_message_ready(entry, manual, cx) {
            self.message_error(msg, cx);
            return None;
        }
        if !self.can_submit_message(!entry.turn.images.is_empty(), cx) {
            return None;
        }
        let mut entry = self.copilot.outbox.pop_front()?;
        self.copilot.error = None;
        entry.turn.channel = self.copilot.channel;
        Some(entry.turn)
    }

    pub(super) fn resend_user_turn(
        &mut self,
        id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(original) = self.copilot.turns.iter().find(|t| t.id == id) else {
            return;
        };
        if original.needs_reattachment {
            self.message_error("原图或编辑器附件未保存，请重新附加后提问。", cx);
            return;
        }
        if original.file_target.is_some() && original.file_target != self.host.files {
            self.message_error("连接或文件身份已变化，请切回原会话后继续。", cx);
            return;
        }
        let mut turn = original.copy_question();
        turn.channel = self.copilot.channel;
        if self.can_submit_message(!turn.images.is_empty(), cx) {
            self.submit_message(turn, window, cx);
        }
    }

    pub(super) fn quote_user_turn(
        &mut self,
        id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(turn) = self.copilot.turns.iter().find(|t| t.id == id) else {
            return;
        };
        let quote = turn
            .user_prompt
            .lines()
            .map(|line| format!("> {line}"))
            .collect::<Vec<_>>()
            .join("\n");
        self.copilot.input.update(cx, |input, cx| {
            let text = format!("{quote}\n\n{}", input.value());
            let end = text.len();
            input.set_value(text, window, cx);
            input.set_selected_range(end..end, cx);
        });
        self.focus_ai_input(window, cx);
        cx.notify();
    }

    pub(super) fn branch_user_turn(
        &mut self,
        id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.queue_busy() {
            self.message_error("请先结束当前任务，再创建分支", cx);
            return;
        }
        let Some(index) = self.copilot.turns.iter().position(|t| t.id == id) else {
            return;
        };
        let mut branch = self.copilot.turns[..=index].to_vec();
        // Archive the whole original. Don't carry one-shot approvals or pending messages over.
        self.archive_active_chat();
        for turn in &mut branch {
            turn.id = Uuid::new_v4();
        }
        self.copilot.turns = branch;
        self.checkpoint_chat(&self.copilot.active_scope.clone(), cx);
        self.copilot.sub_drawer = None;
        self.copilot.auto_follow_bottom = true;
        self.copilot.scroll.handle.scroll_to_bottom();
        self.copilot.notice = Some(ai_notice(tr("已创建分支，原对话保留在历史会话中。"), cx));
        self.focus_ai_input(window, cx);
        cx.notify();
    }

    pub(super) fn render_outbox(&self, theme: &KunTheme, cx: &Context<Self>) -> Option<AnyElement> {
        let queue = &self.copilot.outbox;
        if queue.is_empty() {
            return None;
        }
        let busy = self.queue_busy();
        let rows = queue.iter().enumerate().map(|(index, item)| {
            let id = item.turn.id;
            div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap(px(6.))
                .child(
                    div()
                        .text_color(theme.secondary_text())
                        .child(format!("{}", index + 1)),
                )
                .child(
                    div().min_w_0().flex_1().truncate().child(
                        item.turn
                            .user_prompt
                            .lines()
                            .next()
                            .unwrap_or_default()
                            .to_owned(),
                    ),
                )
                .child(
                    small_icon_button(("ai-remove-queued", index), IconName::X, tr("移除排队消息"))
                        .on_click(cx.listener(move |panel, _, _, cx| {
                            panel.copilot.outbox.retain(|q| q.turn.id != id);
                            cx.notify();
                        })),
                )
        });
        Some(
            div()
                .id("ai-queue")
                .flex()
                .flex_col()
                .min_w_0()
                .gap(px(2.))
                .px(px(8.))
                .py(px(4.))
                .rounded(px(8.))
                .border_1()
                .border_color(theme.line)
                .bg(theme.canvas)
                .text_xs()
                .text_color(theme.text)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .h(px(24.))
                        .child(div().text_color(theme.accent_text()).child(format!(
                            "{} · {}",
                            if busy {
                                tr("排队中")
                            } else {
                                tr("等待继续")
                            },
                            queue.len()
                        )))
                        .when(!busy, |el| {
                            el.child(micro_button("ai-resume-queue", tr("继续发送")).on_click(
                                cx.listener(|panel, _, window, cx| {
                                    panel.send_next_queued(true, window, cx)
                                }),
                            ))
                        }),
                )
                .child(
                    div()
                        .id("ai-queue-rows")
                        .max_h(px(84.))
                        .overflow_y_scroll()
                        .children(rows),
                )
                .test_support()
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests;
