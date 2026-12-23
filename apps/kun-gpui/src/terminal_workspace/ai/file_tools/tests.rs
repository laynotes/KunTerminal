use super::*;
use crate::app::{ai_settings::AiProviders, ide::IdeState};
use gpui_kit::{AppContext, TestAppContext, WeakEntity};
use kun_core::ai::{AiPolicyMode, SwitchActionInfo};
use kun_proto::Connection;

fn write() -> AiToolCall {
    AiToolCall::WriteFile {
        remote_path: "/etc/site.conf".into(),
        content: "port 8080".into(),
        switch_action_id: None,
        overwrite: true,
        backup: false,
        reason: String::new(),
    }
}

fn ide() -> IdeState {
    let mut state = IdeState::default();
    state.profile = Some(Connection {
        id: "id".into(),
        username: "login".into(),
        host: "server.invalid".into(),
        port: 22,
        ..Default::default()
    });
    state.user = "deploy".into();
    state.file_switch = Some(SwitchActionInfo {
        id: "to-deploy".into(),
        target_user: state.user.clone(),
        name: "Ops".into(),
        strategy_display: "su - deploy".into(),
        is_default: false,
    });
    state
}

#[test]
fn file_tools_follow_the_snapshot_without_redirecting_shell_commands() {
    let mut state = ide();
    let target = FileTarget::from_state(&state).unwrap();
    state.user = "login".into();
    state.file_switch = None;
    let login = FileTarget::from_state(&state).unwrap();
    for mut call in [
        write(),
        AiToolCall::ReadFile {
            remote_path: "/etc/site.conf".into(),
            max_bytes: None,
            switch_action_id: Some("other".into()),
            reason: String::new(),
        },
        AiToolCall::ListFiles {
            path: "/etc".into(),
            switch_action_id: None,
            reason: String::new(),
        },
    ] {
        bind_target(&mut call, Some(&target));
        assert_eq!(call.switch_action_id(), Some("to-deploy"));
        if let AiToolCall::WriteFile { backup, .. } = &call {
            assert!(*backup);
            assert!(
                matches!(write_notification("id", &call), Some(PanelEvent::FileWritten {connection_id, switch_action_id: Some(id), path}) if connection_id == "id" && id == "to-deploy" && path == "/etc/site.conf")
            );
        } else {
            assert!(write_notification("id", &call).is_none());
        }
        bind_target(&mut call, None);
        assert_eq!(call.switch_action_id(), Some("to-deploy"));
        bind_target(&mut call, Some(&login));
        assert_eq!(call.switch_action_id(), None);
    }
    let mut command = AiToolCall::ExecCommand {
        command: "id".into(),
        reason: String::new(),
        switch_action_id: None,
    };
    bind_target(&mut command, Some(&target));
    assert!(command.switch_action_id().is_none());
}

#[test]
fn preview_requires_read_permission_and_cannot_authorize_a_write() {
    let mut policy = TurnPolicy {
        mode: AiPolicyMode::Standard,
        guard_production: true,
        allow_privilege: true,
        include_terminal: false,
    };
    let mut call = write();
    assert!(may_preview(&call, policy, false, false));
    call.set_file_switch_action_id(Some("ops".into()));
    assert!(!may_preview(&call, policy, false, false));
    assert!(may_preview(&call, policy, false, true));
    assert!(matches!(
        evaluate_tool_policy(&call, policy.mode, false, true),
        ToolApprovalDecision::NeedsConfirmation { risky: true, .. }
    ));
    policy.mode = AiPolicyMode::Strict;
    assert!(!may_preview(&call, policy, false, true));
    policy.mode = AiPolicyMode::Open;
    assert!(!may_preview(&call, policy, true, false));
}

#[gpui_kit::test]
fn temporary_accounts_and_incomplete_previews_never_start_writes(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_global(AiProviders::default());
    });
    cx.add_empty_window().update(|window, cx| {
        let panel = cx.new(|cx| AiPanel::new(WeakEntity::new_invalid(), window, cx));
        panel.update(cx, |panel, cx| {
            let mut state = ide();
            state.file_switch = None;
            let mut exec = ActiveExecution::new(
                (&panel.copilot).into(),
                Uuid::new_v4(),
                Some("id".into()),
                "host".into(),
                false,
                vec![],
                None,
            );
            exec.file_target = FileTarget::from_state(&state);
            assert!(panel.check_file_access(&exec, &write(), cx).is_err());
            state.file_switch = ide().file_switch;
            exec.file_target = FileTarget::from_state(&state);
            exec.policy.allow_privilege = false;
            let mut call = write();
            bind_target(&mut call, exec.file_target.as_ref());
            assert!(panel.check_file_access(&exec, &call, cx).is_err());
            let id = Uuid::new_v4();
            for preview in [
                WritePreview::NotRequested,
                WritePreview::Loading,
                WritePreview::Failed("denied".into()),
            ] {
                panel.copilot.pending_action = Some(PendingToolAction {
                    id,
                    call: write(),
                    preview,
                    command_input: None,
                    selected_switch_id: None,
                    available_switches: vec![],
                    elevated: false,
                    risky: true,
                    production: false,
                    can_session_allow_ro_priv: false,
                    connection_id: Some("id".into()),
                    host_name: "host".into(),
                });
                assert!(!panel.can_apply_pending(id, cx));
                panel.approve_pending_tool(id, false, window, cx);
                assert_eq!(panel.copilot.pending_action.as_ref().unwrap().id, id);
            }
        });
    });
}

#[gpui_kit::test]
fn elevated_write_card_requires_preview_before_apply_and_supports_retry(cx: &mut TestAppContext) {
    use super::super::model::{Turn, TurnStatus};
    use gpui_kit::{base::Root, test::TestWindowExt};
    use kun_core::ai::AiExecutionChannel;
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_global(AiProviders::default());
        cx.set_reduce_motion(true);
    });
    let mut panel = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| {
            let mut view = AiPanel::new(WeakEntity::new_invalid(), window, cx);
            let mut turn = Turn::new_user_turn(
                "update".into(),
                None,
                vec![],
                None,
                None,
                vec![],
                AiExecutionChannel::BackgroundSsh,
            );
            turn.status = TurnStatus::WaitingApproval;
            view.copilot.pending_turn_id = Some(turn.id);
            view.copilot.turns.push(turn);
            let state = ide();
            let mut call = write();
            bind_target(&mut call, FileTarget::from_state(&state).as_ref());
            view.copilot.pending_action = Some(PendingToolAction {
                id: Uuid::new_v4(),
                call,
                command_input: None,
                selected_switch_id: Some("to-deploy".into()),
                available_switches: state.file_switch.into_iter().collect(),
                preview: WritePreview::NotRequested,
                elevated: true,
                risky: true,
                production: true,
                can_session_allow_ro_priv: false,
                connection_id: Some("id".into()),
                host_name: "server".to_owned(),
            });
            view
        });
        panel = Some(view.clone());
        Root::new(view, window, cx)
    });
    let panel = panel.unwrap();
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert!(window.find("ai-tool-preview").visible());
        assert!(window.find_all("ai-tool-approve").is_empty());
        assert!(window.find_all("ai-tool-allow-session").is_empty());
        panel.update(cx, |view, cx| {
            view.copilot.pending_action.as_mut().unwrap().preview =
                WritePreview::Failed("denied".into());
            cx.notify();
        });
        window.render_frame(cx);
        assert!(window.find("ai-tool-preview").visible());
        assert!(window.find_all("ai-tool-approve").is_empty());
    });
}
