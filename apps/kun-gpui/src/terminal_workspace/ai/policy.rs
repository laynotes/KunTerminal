//! Host-specific tool preferences. Session grants, approvals, drafts and
//! in-flight execution snapshots never enter the preferences store.
use gpui_kit::{App, Context, Global};
use kun_core::{
    ConfigStore,
    ai::AiPolicyMode,
    config::{AiToolPolicy, HostToolPolicy},
};
use std::{collections::HashMap, time::SystemTime};

use super::{AiPanel, Copilot, ai_error, ai_notice};
use crate::{i18n::tr, persistence::DesktopRuntime};

#[derive(Default)]
pub(super) struct PolicyMemory {
    pub(super) saved: Option<HostToolPolicy>,
    modified: Option<SystemTime>,
    // Unsaved targets (including each local pane) live only in this panel.
    ephemeral: HashMap<String, AiToolPolicy>,
}

struct Changed(String);
impl Global for Changed {}

pub(super) fn observe_changes(cx: &mut Context<AiPanel>) {
    cx.observe_global::<Changed>(|panel, cx| {
        let scope = cx.global::<Changed>().0.clone();
        if panel.copilot.active_scope == scope
            && let Some(id) = panel.host.connection_id.clone()
        {
            panel.copilot.load_policy(&scope, Some(&id), cx);
            if !panel.sync_active_execution_policy(&scope, cx) {
                cx.notify();
            }
        }
    })
    .detach();
}

fn config(cx: &App) -> Option<&ConfigStore> {
    cx.try_global::<DesktopRuntime>()
        .map(|runtime| &runtime.config)
}

fn modified(config: &ConfigStore) -> Option<SystemTime> {
    config.path().metadata().and_then(|m| m.modified()).ok()
}

impl Copilot {
    pub(super) fn bind_policy(&mut self, scope: &str, connection: Option<&str>, cx: &App) {
        // The host is mounted on every draw. Reload only on a scope change or
        // when an edit to the saved route may have revoked its preferences.
        if self.active_scope == scope
            && (connection.is_none()
                || config(cx).and_then(modified) == self.policy_memory.modified)
        {
            return;
        }
        self.load_policy(scope, connection, cx);
    }

    fn load_policy(&mut self, scope: &str, connection: Option<&str>, cx: &App) {
        let store = config(cx);
        self.policy_memory.modified = store.and_then(modified);
        let saved = store
            .zip(connection)
            .and_then(|(store, id)| store.load_ai_tool_policy(id).ok().flatten());
        let settings = if let Some(record) = &saved {
            self.policy_memory.ephemeral.remove(scope);
            record.settings
        } else {
            self.policy_memory
                .ephemeral
                .get(scope)
                .copied()
                .unwrap_or_default()
        };
        self.policy_memory.saved = saved;
        self.apply_policy(settings);
    }

    fn apply_policy(&mut self, settings: AiToolPolicy) {
        self.policy_mode = settings.mode;
        self.channel = settings.channel;
        self.production_guard = settings.guard_production;
        self.allow_privilege_escalation = settings.allow_privilege;
    }

    pub(super) fn policy_scope_label(&self) -> &'static str {
        if self.policy_memory.saved.is_some() {
            tr("本机自动记忆此连接")
        } else {
            tr("仅本次会话")
        }
    }
}

impl AiPanel {
    fn sync_active_execution_policy(&mut self, scope: &str, cx: &mut Context<Self>) -> bool {
        if scope != self.copilot.active_scope {
            return false;
        }
        let state = &mut self.copilot;
        if let Some(exec) = state.executions.get_mut(scope) {
            exec.policy.mode = state.policy_mode;
            exec.policy.guard_production = state.production_guard;
            exec.policy.allow_privilege = state.allow_privilege_escalation;
            let read_only = exec.policy.mode == AiPolicyMode::ReadOnly;
            if read_only {
                exec.tool_queue.clear();
                exec.grants.clear();
            } else if !exec.policy.allow_privilege {
                exec.tool_queue
                    .retain(|req| req.call.switch_action_id().is_none());
                exec.grants.clear();
            }
            if let Some(pending) = &mut state.pending_action {
                if !exec.policy.allow_privilege {
                    pending.available_switches.clear();
                }
                // Withdraw the card rather than silently changing its execution identity.
                if read_only
                    || (!exec.policy.allow_privilege && pending.selected_switch_id.is_some())
                {
                    self.abort_active_turn(cx);
                    return true;
                }
            }
        }
        false
    }

    pub(super) fn edit_policy(
        &mut self,
        scope: &str,
        edit: impl FnOnce(&mut AiToolPolicy),
        cx: &mut Context<Self>,
    ) {
        if scope != self.copilot.active_scope {
            return;
        }
        let state = &mut self.copilot;
        if let Some(record) = &state.policy_memory.saved {
            let Some(saved) =
                config(cx).and_then(|store| store.edit_ai_tool_policy(record, edit).ok())
            else {
                state.load_policy(scope, self.host.connection_id.as_deref(), cx);
                state.error = Some(ai_error(tr("保存 AI 权限失败，请检查连接和配置文件。"), cx));
                cx.notify();
                return;
            };
            state.apply_policy(saved.settings);
            state.policy_memory.saved = Some(saved);
            state.policy_memory.modified = config(cx).and_then(modified);
            cx.set_global(Changed(scope.to_owned()));
        } else {
            let settings = state
                .policy_memory
                .ephemeral
                .entry(scope.to_owned())
                .or_default();
            edit(settings);
            let latest = *settings;
            if latest == AiToolPolicy::default() {
                state.policy_memory.ephemeral.remove(scope);
            }
            state.apply_policy(latest);
        }
        if self.sync_active_execution_policy(scope, cx) {
            return;
        }
        cx.notify();
    }

    pub(super) fn reset_policy(&mut self, scope: &str, cx: &mut Context<Self>) {
        if scope != self.copilot.active_scope {
            return;
        }
        self.copilot.error = None;
        self.edit_policy(scope, |s| *s = AiToolPolicy::default(), cx);
        if self.copilot.error.is_none() {
            self.copilot.notice = Some(ai_notice(tr("已恢复内置工具的默认权限。"), cx));
        }
    }
}

#[cfg(test)]
mod tests;
