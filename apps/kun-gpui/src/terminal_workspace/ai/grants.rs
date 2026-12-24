//! Task grants live only in the active execution. Never put them into a
//! connection's preferences, queued messages or archived chats.
use std::borrow::Cow;

use gpui_kit::{App, Context};
use kun_core::ConfigStore;
use kun_core::ai::{AiExecutionChannel, AiToolCall, available_switch_actions, tools::TaskGrant};
use uuid::Uuid;

use super::{ActiveExecution, AiPanel, PendingToolAction};
use crate::persistence::DesktopRuntime;

#[derive(PartialEq, Eq)]
enum Target {
    Local,
    Terminal(String, Option<String>, u64),
    Ssh,
}

#[derive(Default)]
pub(super) struct TaskGrants {
    target: Option<Target>,
    entries: Vec<TaskGrant>,
}

impl TaskGrants {
    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }

    pub(super) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    #[cfg(test)]
    pub(super) fn fixture(&mut self) {
        self.target = Some(Target::Local);
        self.entries.push(TaskGrant::ElevatedReads("ops".into()));
    }
}

impl PendingToolAction {
    // Re-evaluate edits and the account picker on render and again on click.
    // Avoid cloning write payloads and previews.
    pub(super) fn effective_call(&self, cx: &App) -> Cow<'_, AiToolCall> {
        match (&self.call, &self.command_input) {
            (AiToolCall::ExecCommand { reason, .. }, Some(input)) => {
                Cow::Owned(AiToolCall::ExecCommand {
                    command: input.read(cx).value().trim().to_owned(),
                    switch_action_id: self.selected_switch_id.clone(),
                    reason: reason.clone(),
                })
            }
            _ => Cow::Borrowed(&self.call),
        }
    }
}

impl ActiveExecution {
    pub(super) fn grant_for(&self, call: &AiToolCall) -> Option<TaskGrant> {
        if let Some(id) = call.switch_action_id()
            && (!self.policy.allow_privilege || !self.switches.iter().any(|s| s.id == id))
        {
            return None;
        }
        TaskGrant::for_call(
            call,
            self.policy.mode,
            self.production && self.policy.guard_production,
        )
    }

    fn grant_target(
        &self,
        channel: AiExecutionChannel,
        call: &AiToolCall,
        cx: &App,
    ) -> Option<Target> {
        if channel == AiExecutionChannel::ForegroundPty {
            let pane = self.terminal.as_ref()?.resolve(cx)?;
            let view = pane.read(cx);
            return (view.connection_id == self.connection_id).then(|| {
                Target::Terminal(
                    view.session_id.clone(),
                    view.reported_user().map(str::to_owned),
                    view.terminal_input_generation,
                )
            });
        }
        let Some(id) = &self.connection_id else {
            // The local command path also resolves the original session
            // immediately before starting the child shell.
            self.terminal.as_ref()?.resolve(cx)?;
            return self.local_cwd.as_ref().map(|_| Target::Local);
        };
        let store = cx
            .try_global::<DesktopRuntime>()
            .map(|r| r.config.clone())
            .unwrap_or_else(ConfigStore::default_store);
        // Compare the saved connection, user and jump hosts with the original
        // turn before granting as well as when reusing the authorization.
        let host = store.load_ai_tool_policy(id).ok()??;
        if self.grant_host.as_ref() != Some(&host) {
            return None;
        }
        if let Some(action) = call.switch_action_id() {
            let saved = self.switches.iter().find(|s| s.id == action)?;
            if !available_switch_actions(&store.load_readonly(), id).contains(saved) {
                return None;
            }
        }
        Some(Target::Ssh)
    }

    pub(super) fn authorize_task(
        &mut self,
        channel: AiExecutionChannel,
        call: &AiToolCall,
        expected: &TaskGrant,
        cx: &App,
    ) -> bool {
        let Some(grant) = self.grant_for(call).filter(|grant| grant == expected) else {
            return false;
        };
        let Some(target) = self.grant_target(channel, call, cx) else {
            return false;
        };
        if self.grants.target.as_ref() != Some(&target) {
            self.grants.clear();
            self.grants.target = Some(target);
        }
        if !self.grants.entries.contains(&grant) {
            self.grants.entries.push(grant);
        }
        true
    }

    pub(super) fn task_allows(
        &mut self,
        channel: AiExecutionChannel,
        call: &AiToolCall,
        cx: &App,
    ) -> bool {
        if self.grants.is_empty()
            || !self
                .grant_for(call)
                .is_some_and(|g| self.grants.entries.contains(&g))
        {
            return false;
        }
        if self.grants.target != self.grant_target(channel, call, cx) {
            self.grants.clear();
            return false;
        }
        true
    }
}

impl AiPanel {
    pub(super) fn revoke_task_grants(&mut self, scope: &str, id: Uuid, cx: &mut Context<Self>) {
        if scope == self.copilot.active_scope
            && let Some(exec) = self.copilot.execution_mut(scope, id)
        {
            exec.grants.clear();
            cx.notify();
        }
    }
}
