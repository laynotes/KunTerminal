use super::super::{AiHost, model::TurnPolicy};
use super::*;
use crate::app::ai_settings::AiProviders;
use crate::terminal_view::TerminalView;
use crate::terminal_workspace::DetachedTerminal;
use crate::theme::ThemeSkin;
use gpui_kit::{AppContext, TestAppContext, WeakEntity, base::Root, test::TestWindowExt};
use kun_core::ai::{AiExecutionChannel, AiPolicyMode};
use kun_proto::Connection;
use std::{fs, sync::Arc};

fn setup(cx: &mut TestAppContext) -> (tempfile::TempDir, ConfigStore) {
    let dir = tempfile::tempdir().unwrap();
    let store = ConfigStore::at(dir.path().join("config.json"));
    fs::write(store.path(),r#"{"settings":{"mcpPolicy":"open"},"connections":[{"id":"A","host":"a.test"},{"id":"B","host":"b.test"}]}"#).unwrap();
    cx.update(|app| {
        app.set_global(DesktopRuntime::with_config(store.clone()));
        app.set_global(AiProviders::default());
        gpui_kit::init(app);
        app.set_reduce_motion(true);
    });
    (dir, store)
}

fn remote(id: &str, cx: &App) -> AiHost {
    AiHost::ide(
        Some(&Connection {
            id: id.to_owned(),
            host: format!("{}.test", id.to_ascii_lowercase()),
            ..Default::default()
        }),
        None,
        cx,
    )
}

#[gpui_kit::test]
fn saved_connections_restore_across_panels_and_local_scopes_stay_ephemeral(
    cx: &mut TestAppContext,
) {
    let (_dir, store) = setup(cx);
    cx.add_empty_window().update(|window, app| {
        let panel = app.new(|cx| AiPanel::new(WeakEntity::new_invalid(), window, cx));
        let local = app.new(|cx| {
            TerminalView::new(
                "session-A".into(),
                "tab-A".into(),
                "A",
                Some("A".into()),
                Arc::new(DetachedTerminal),
                ThemeSkin::Paper,
                14.,
                cx,
            )
        });
        panel.update(app, |panel, cx| {
            panel.bind_host(AiHost::terminal(Some(&local), cx), window, cx);
            assert_eq!(panel.copilot.policy_mode, AiPolicyMode::Standard);
            let snapshot = TurnPolicy::from(&panel.copilot);
            panel.edit_policy(
                "conn:A",
                |p| {
                    p.mode = AiPolicyMode::Strict;
                    p.channel = AiExecutionChannel::ForegroundPty;
                    p.allow_privilege = false;
                    p.guard_production = false;
                },
                cx,
            );
            assert_eq!(snapshot.mode, AiPolicyMode::Standard);
            panel.bind_host(remote("B", cx), window, cx);
            panel.edit_policy("conn:A", |p| p.mode = AiPolicyMode::Open, cx);
            assert_eq!(panel.copilot.policy_mode, AiPolicyMode::Standard);
            assert!(panel.copilot.production_guard && panel.copilot.allow_privilege_escalation);
            assert_eq!(panel.copilot.channel, AiExecutionChannel::BackgroundSsh);
            let saved = fs::read(store.path()).unwrap();
            panel.bind_host(AiHost::terminal(None, cx), window, cx);
            panel.edit_policy("global", |p| p.mode = AiPolicyMode::ReadOnly, cx);
            panel.bind_host(AiHost::ide(None, None, cx), window, cx);
            assert_eq!(panel.copilot.policy_mode, AiPolicyMode::Standard);
            panel.bind_host(AiHost::terminal(None, cx), window, cx);
            assert_eq!(panel.copilot.policy_mode, AiPolicyMode::ReadOnly);
            assert_eq!(saved, fs::read(store.path()).unwrap());
        });
        let second = app.new(|cx| AiPanel::new(WeakEntity::new_invalid(), window, cx));
        second.update(app, |panel, cx| {
            panel.bind_host(AiHost::terminal(None, cx), window, cx);
            assert_eq!(panel.copilot.policy_mode, AiPolicyMode::Standard);
            panel.bind_host(remote("A", cx), window, cx);
            assert_eq!(panel.copilot.policy_mode, AiPolicyMode::Strict);
            assert_eq!(panel.copilot.channel, AiExecutionChannel::ForegroundPty);
            assert!(!panel.copilot.production_guard && !panel.copilot.allow_privilege_escalation);
            panel.reset_policy("conn:A", cx);
            assert_eq!(
                store.load_ai_tool_policy("A").unwrap().unwrap().settings,
                AiToolPolicy::default()
            );
        });
    });
}

#[gpui_kit::test]
fn policy_switches_update_in_place_and_remember_each_guard(cx: &mut TestAppContext) {
    let (_dir, store) = setup(cx);
    let (_, cx) = cx.add_window_view(|window, cx| {
        let panel = cx.new(|cx| AiPanel::new(WeakEntity::new_invalid(), window, cx));
        panel.update(cx, |p, cx| p.bind_host(remote("A", cx), window, cx));
        Root::new(panel, window, cx)
    });
    cx.run_until_parked();
    cx.update(|window, app| {
        window.render_frame(app);
        window.click("ai-shield", app);
    });
    for (button, guard, privilege) in [
        ("ai-mode-Open", false, true),
        ("ai-toggle-prod", true, true),
        ("ai-toggle-priv", true, false),
        ("ai-toggle-priv", true, true),
        ("ai-mode-Standard", true, true),
        ("ai-toggle-prod", false, true),
        ("ai-mode-Open", true, true),
        ("ai-mode-Strict", false, true),
        ("ai-policy-reset", true, true),
        ("ai-mode-Open", false, true),
    ] {
        cx.run_until_parked();
        cx.update(|window, app| {
            window.render_frame(app);
            window.click(button, app);
        });
        cx.run_until_parked();
        cx.update(|window, app| {
            window.render_frame(app);
            assert_eq!(
                window.find("ai-toggle-prod").checked(),
                Some(guard),
                "{button}"
            );
            assert_eq!(
                window.find("ai-toggle-priv").checked(),
                Some(privilege),
                "{button}"
            );
            let saved = store.load_ai_tool_policy("A").unwrap().unwrap().settings;
            assert_eq!(saved.guard_production, guard, "{button}");
            assert_eq!(saved.allow_privilege, privilege, "{button}");
        });
    }
}

#[gpui_kit::test]
fn permission_popup_saves_to_this_host_and_updates_other_windows(cx: &mut TestAppContext) {
    let (_dir, store) = setup(cx);
    let mut views = Vec::new();
    let (_, cx) = cx.add_window_view(|window, cx| {
        for _ in 0..2 {
            let panel = cx.new(|cx| AiPanel::new(WeakEntity::new_invalid(), window, cx));
            panel.update(cx, |p, cx| p.bind_host(remote("A", cx), window, cx));
            views.push(panel);
        }
        Root::new(views[0].clone(), window, cx)
    });
    cx.run_until_parked();
    cx.update(|window, app| {
        window.render_frame(app);
        window.click("ai-shield", app);
        window.render_frame(app);
        assert!(window.find("ai-policy-reset").visible());
        window.click("ai-mode-Strict", app);
    });
    cx.run_until_parked();
    cx.update(|window, app| {
        assert_eq!(
            store
                .load_ai_tool_policy("A")
                .unwrap()
                .unwrap()
                .settings
                .mode,
            AiPolicyMode::Strict
        );
        assert_eq!(views[1].read(app).copilot.policy_mode, AiPolicyMode::Strict);
        window.render_frame(app);
        if window.find_all("ai-policy-reset").is_empty() {
            window.click("ai-shield", app);
            window.render_frame(app);
        }
        window.click("ai-policy-reset", app);
    });
    cx.run_until_parked();
    cx.update(|_, app| {
        assert_eq!(
            views[1].read(app).copilot.policy_mode,
            AiPolicyMode::Standard
        );
        assert_eq!(
            store.load_ai_tool_policy("A").unwrap().unwrap().settings,
            AiToolPolicy::default()
        );
    });
}

#[gpui_kit::test]
fn policy_mode_edit_updates_the_active_execution_policy(cx: &mut TestAppContext) {
    use super::super::model::ActiveExecution;
    let (_dir, _store) = setup(cx);
    cx.add_empty_window().update(|window, app| {
        let panel = app.new(|cx| AiPanel::new(WeakEntity::new_invalid(), window, cx));
        panel.update(app, |panel, cx| {
            panel.bind_host(remote("A", cx), window, cx);
            let scope = panel.copilot.active_scope.clone();
            panel.copilot.executions.insert(
                scope.clone(),
                ActiveExecution::new(
                    (&panel.copilot).into(),
                    uuid::Uuid::new_v4(),
                    Some("A".into()),
                    "A".into(),
                    false,
                    vec![],
                    None,
                ),
            );
            assert_eq!(panel.copilot.executions[&scope].policy.mode, AiPolicyMode::Standard);
            panel.edit_policy(
                &scope,
                |p| {
                    p.mode = AiPolicyMode::Open;
                    p.allow_privilege = false;
                    p.guard_production = true;
                },
                cx,
            );
            assert_eq!(panel.copilot.policy_mode, AiPolicyMode::Open);
            let policy = panel.copilot.executions[&scope].policy;
            assert_eq!(policy.mode, AiPolicyMode::Open);
            assert!(!policy.allow_privilege);
            assert!(policy.guard_production);

            let exec = panel.copilot.executions.get_mut(&scope).unwrap();
            let trace = uuid::Uuid::new_v4();
            exec.active_trace_id = Some(trace);
            exec.tool_queue.push_back(kun_core::ai::ToolRequest {
                call: kun_core::ai::AiToolCall::ExecCommand {
                    command: "pwd".into(),
                    switch_action_id: None,
                    reason: String::new(),
                },
                native: None,
                remaining_steps: vec![],
            });
            panel.edit_policy(&scope, |p| p.set_mode(AiPolicyMode::ReadOnly), cx);
            let exec = &panel.copilot.executions[&scope];
            assert!(exec.tool_queue.is_empty());
            assert_eq!(exec.active_trace_id, Some(trace));
        });
    });
}

#[gpui_kit::test]
fn disabling_privilege_removes_elevated_queued_tools_and_clears_grants(cx: &mut TestAppContext) {
    use super::super::model::ActiveExecution;
    let (_dir, _store) = setup(cx);
    cx.add_empty_window().update(|window, app| {
        let panel = app.new(|cx| AiPanel::new(WeakEntity::new_invalid(), window, cx));
        panel.update(app, |panel, cx| {
            panel.bind_host(remote("A", cx), window, cx);
            let scope = panel.copilot.active_scope.clone();
            let mut exec = ActiveExecution::new(
                (&panel.copilot).into(),
                uuid::Uuid::new_v4(),
                Some("A".into()),
                "A".into(),
                false,
                vec![],
                None,
            );
            exec.policy.allow_privilege = true;
            exec.grants.fixture();
            exec.tool_queue.push_back(kun_core::ai::ToolRequest {
                call: kun_core::ai::AiToolCall::ExecCommand {
                    command: "cat /etc/shadow".into(),
                    switch_action_id: Some("ops".into()),
                    reason: String::new(),
                },
                native: None,
                remaining_steps: vec![],
            });
            exec.tool_queue.push_back(kun_core::ai::ToolRequest {
                call: kun_core::ai::AiToolCall::ExecCommand {
                    command: "pwd".into(),
                    switch_action_id: None,
                    reason: String::new(),
                },
                native: None,
                remaining_steps: vec![],
            });
            panel.copilot.executions.insert(scope.clone(), exec);
            panel.edit_policy(&scope, |p| p.allow_privilege = false, cx);
            let exec = &panel.copilot.executions[&scope];
            assert!(!exec.policy.allow_privilege);
            assert!(exec.grants.is_empty());
            assert_eq!(exec.tool_queue.len(), 1);
            assert!(exec.tool_queue[0].call.switch_action_id().is_none());
        });
    });
}
