use super::super::{
    AiHost,
    model::{ActiveExecution, ToolRun, Turn},
};
use super::*;
use crate::{app::ai_settings::AiProviders, theme::KunTheme};
use gpui_kit::{AppContext, TestAppContext, WeakEntity, base::Root, test::TestWindowExt};
use kun_core::ai::{AiPolicyMode, SwitchActionInfo, ToolRequest};

fn fixture(panel: &mut AiPanel, cx: &mut Context<AiPanel>) -> Uuid {
    let mut turn = Turn::new_user_turn(
        "Inspect".into(),
        None,
        vec![],
        None,
        None,
        vec![],
        AiExecutionChannel::BackgroundSsh,
    );
    turn.react_steps = 2;
    turn.investigation.max_steps = Some(20);
    turn.workflow.planned = vec![
        "Verify".into(),
        "Read logs".into(),
        "Check status".into(),
        "Review".into(),
    ];
    turn.workflow.login = "login".into();
    turn.status = TurnStatus::RunningTool;
    let id = turn.id;
    let mut execution = ActiveExecution::new(
        (&panel.copilot).into(),
        id,
        Some("fixture".into()),
        "example".into(),
        false,
        vec![SwitchActionInfo {
            id: "ops".into(),
            name: "change".into(),
            target_user: "ops".into(),
            strategy_display: "su - root → su - ops".into(),
            is_default: false,
        }],
        None,
    );
    execution.policy.mode = AiPolicyMode::Strict;
    let call = AiToolCall::ExecCommand {
        command: "pwd".into(),
        switch_action_id: Some("ops".into()),
        reason: "Observe".into(),
    };
    execution.tool_queue.push_back(ToolRequest {
        call: call.clone(),
        native: None,
        remaining_steps: vec![],
    });
    panel
        .copilot
        .executions
        .insert(panel.copilot.active_scope.clone(), execution);
    panel.copilot.turns.push(turn);
    let scope = panel.copilot.active_scope.clone();
    let mut info = panel.describe_run(&scope, id, &call, true, cx);
    assert!(info.caption().contains("login"));
    assert!(info.caption().contains("su - root → su - ops"));
    info.live = "download 52%".into();
    panel.copilot.turns[0].steps.push(TurnStep::Tool(ToolRun {
        id: Uuid::new_v4(),
        native_call: None,
        info,
        tool_name: "exec_command".into(),
        title: "Inspect".into(),
        command_or_target: "pwd".into(),
        switched_user: None,
        state: ToolRunState::Running,
        started_at: None,
        exit_code: None,
        duration_ms: None,
        output: String::new(),
        backup_path: None,
        expanded: false,
        compacted: false,
    }));
    id
}

#[gpui_kit::test]
fn tightening_policy_withdraws_pending_approvals(cx: &mut TestAppContext) {
    cx.update(|app| {
        gpui_kit::init(app);
        app.set_global(AiProviders::default());
    });
    cx.add_empty_window().update(|window, app| {
        for elevated in [false, true] {
            let panel = app.new(|cx| AiPanel::new(WeakEntity::new_invalid(), window, cx));
            panel.update(app, |panel, cx| {
                let id = fixture(panel, cx);
                let scope = panel.copilot.active_scope.clone();
                let exec = panel.copilot.execution_mut(&scope, id).unwrap();
                if !elevated {
                    let AiToolCall::ExecCommand {
                        switch_action_id, ..
                    } = &mut exec.tool_queue[0].call
                    else {
                        unreachable!()
                    };
                    *switch_action_id = None;
                }
                panel.run_next_queued_tool(scope.clone(), id, window, cx);
                let card = panel.copilot.pending_action.as_ref().unwrap().id;
                panel.edit_policy(
                    &scope,
                    |p| {
                        if elevated {
                            p.allow_privilege = false;
                        } else {
                            p.set_mode(AiPolicyMode::ReadOnly);
                        }
                    },
                    cx,
                );
                assert!(panel.copilot.pending_action.is_none());
                panel.approve_pending_tool(card, None, window, cx);
                assert_eq!(panel.copilot.turns[0].status, TurnStatus::Cancelled);
                assert_eq!(panel.copilot.turns[0].tool_count(), 1);
            });
        }
    });
}

#[gpui_kit::test]
fn progress_has_no_budget_and_pauses_before_the_next_approval(cx: &mut TestAppContext) {
    cx.update(|app| {
        gpui_kit::init(app);
        app.set_global(AiProviders::default());
        app.set_reduce_motion(true);
    });
    let mut holder = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let panel = cx.new(|cx| {
            let mut panel = AiPanel::new(WeakEntity::new_invalid(), window, cx);
            panel.mount(
                AiHost::ide(None, None, cx),
                334.,
                &KunTheme::light(),
                false,
                window,
                cx,
            );
            fixture(&mut panel, cx);
            panel
        });
        holder = Some(panel.clone());
        Root::new(panel, window, cx)
    });
    let panel = holder.unwrap();
    cx.run_until_parked();
    cx.update(|window, app| {
        window.render_frame(app);
        let title = window.find(("ai-proc-title", 0usize));
        let text = title.label().unwrap();
        assert!(text.contains("Inspect") && !text.contains("2/20"), "{text}");
        assert!(window.find(("ai-workflow", 0usize)).visible());
        assert!(window.find(("ai-task-expand", 0usize)).visible());
        let live = window.find(("ai-live", 0usize)).label().unwrap().to_owned();
        assert!(live.contains("52%"), "{live}");
        window.click(("ai-pause-after", 0usize), app);
        panel.update(app, |panel, cx| {
            let scope = panel.copilot.active_scope.clone();
            let turn = &mut panel.copilot.turns[0];
            assert!(turn.workflow.pause_requested);
            let id = turn.id;
            let TurnStep::Tool(run) = &mut turn.steps[0] else {
                panic!()
            };
            run.state = ToolRunState::Succeeded;
            panel.run_next_queued_tool(scope.clone(), id, window, cx);
            assert_eq!(
                panel
                    .copilot
                    .execution(&scope, id)
                    .unwrap()
                    .tool_queue
                    .len(),
                1
            );
            assert!(panel.copilot.pending_action.is_none());
            assert_eq!(panel.copilot.turns[0].workflow.hold, Some(Hold::Paused));
        });
        window.render_frame(app);
        assert!(window.find(("ai-task-skip", 0usize)).visible());
        window.click(("ai-task-resume", 0usize), app);
        let state = &panel.read(app).copilot;
        assert!(state.pending_action.is_some());
        assert!(state.execution(&state.active_scope, state.pending_turn_id.unwrap())
            .unwrap().grant_for(&state.pending_action.as_ref().unwrap().call).is_none());
        assert_eq!(state.turns[0].status, TurnStatus::WaitingApproval);
        assert_eq!(state.turns[0].tool_count(), 1);
    });
}

#[gpui_kit::test]
fn failed_prerequisites_clear_the_batch_and_drop_temporary_grants(cx: &mut TestAppContext) {
    cx.update(|app| {
        gpui_kit::init(app);
        app.set_global(AiProviders::default());
    });
    cx.add_empty_window().update(|window, app| {
        let panel = app.new(|cx| AiPanel::new(WeakEntity::new_invalid(), window, cx));
        panel.update(app, |panel, cx| {
            let id = fixture(panel, cx);
            let scope = panel.copilot.active_scope.clone();
            let exec = panel.copilot.execution_mut(&scope, id).unwrap();
            exec.grants.fixture();
            exec.advance_queue = true;
            panel.stop_dependent_steps(&scope, id, Some(Hold::Unknown));
            assert!(panel.pause_at_boundary(&scope, id, cx));
            let exec = panel.copilot.execution(&scope, id).unwrap();
            assert!(exec.tool_queue.is_empty() && !exec.advance_queue && exec.grants.is_empty());
            assert_eq!(panel.copilot.turns[0].status, TurnStatus::Paused);
            assert!(panel.copilot.turns[0].workflow.planned.is_empty());
            assert!(panel.abort_active_turn(cx));
            assert!(panel.copilot.turns[0].retry_answer_only());
        });
    });
}

#[test]
fn distinguish_read_failures_from_failed_and_unconfirmed_mutations() {
    let mut info = RunInfo::default();
    assert_eq!(info.failed("error", false), Some(Hold::Failed));
    assert_eq!(
        info.failed("zsh:1: parse error near 'do'", false),
        Some(Hold::Failed)
    );
    assert_eq!(
        info.hint,
        Some("命令有语法错误，请检查换行、引号和语句分隔符。")
    );
    assert_eq!(
        info.failed("ACTION_RESULT_UNKNOWN", true),
        Some(Hold::Unknown)
    );
    info.read_only = true;
    assert_eq!(info.failed("Permission denied", false), None);
    assert_eq!(
        info.hint,
        Some("请核对执行用户、文件权限和已保存的切换动作。")
    );
    let mut preflight = RunInfo::default();
    preflight.preflight = true;
    assert_eq!(
        preflight.failed("指定的提权快捷命令不存在或已不可用", true),
        None
    );
}

#[gpui_kit::test]
fn ordinary_script_failures_return_to_the_model_and_skip_the_batch(cx: &mut TestAppContext) {
    cx.update(|app| {
        gpui_kit::init(app);
        app.set_global(AiProviders::default());
    });
    cx.add_empty_window().update(|window, app| {
        let panel = app.new(|cx| AiPanel::new(WeakEntity::new_invalid(), window, cx));
        panel.update(app, |panel, cx| {
            let id = fixture(panel, cx);
            let scope = panel.copilot.active_scope.clone();
            let exec = panel.copilot.execution_mut(&scope, id).unwrap();
            exec.policy.mode = AiPolicyMode::Open;
            exec.grants.fixture();
            let describe = |cmd: &str| AiToolCall::ExecCommand {
                command: cmd.to_owned(),
                switch_action_id: None,
                reason: String::new(),
            };
            let mut info = panel.describe_run(
                &scope,
                id,
                &describe("echo probe; command -v timeout gtimeout"),
                true,
                cx,
            );
            assert!(info.ordinary_script && !info.read_only);
            let hold = info.failed("not found", false);
            assert_eq!(hold, None);
            let TurnStep::Tool(run) = &mut panel.copilot.turns[0].steps[0] else {
                unreachable!()
            };
            run.info = info;
            run.exit_code = Some(1);
            run.state = ToolRunState::Failed;
            panel.stop_dependent_steps(&scope, id, hold);
            assert!(!panel.pause_at_boundary(&scope, id, cx));
            let exec = panel.copilot.execution(&scope, id).unwrap();
            assert!(exec.tool_queue.is_empty() && exec.grants.is_empty());
            assert_eq!(exec.policy.mode, AiPolicyMode::Open);
            let mut scan = panel.describe_run(
                &scope,
                id,
                &describe("du -sm \"$HOME\"/* | sort -rn | head -18"),
                true,
                cx,
            );
            scan.local_bg = true;
            assert_eq!(scan.failed("后台命令执行超时，已终止。", true), None);
            assert_eq!(
                scan.failed("ACTION_RESULT_UNKNOWN", false),
                Some(Hold::Unknown)
            );
            assert_eq!(scan.failed("ssh_failed", true), Some(Hold::Unknown));
            let mut risky =
                panel.describe_run(&scope, id, &describe("rm -rf /tmp/example"), true, cx);
            assert_eq!(risky.failed("failure", false), Some(Hold::Failed));
        });
    });
}

#[gpui_kit::test]
fn diagnostic_ssh_timeout_and_grep_exit_one_recover_even_on_production_or_elevated(
    cx: &mut TestAppContext,
) {
    cx.update(|app| {
        gpui_kit::init(app);
        app.set_global(AiProviders::default());
    });
    cx.add_empty_window().update(|window, app| {
        let panel = app.new(|cx| AiPanel::new(WeakEntity::new_invalid(), window, cx));
        panel.update(app, |panel, cx| {
            let id = fixture(panel, cx);
            let scope = panel.copilot.active_scope.clone();
            let exec = panel.copilot.execution_mut(&scope, id).unwrap();
            exec.production = true;

            let ob_cmd = r#"cd /home/admin/myoceanbase/oceanbase_name/log; ls -la --time-style=+%F_%T observer.log* 2>/dev/null | awk '{print $6, $7}' | sort | tail -8; echo "=== files containing 12-29 09:3x/09:4x ==="; grep -l "2026-12-29 09:4" observer.log* 2>/dev/null | head"#;
            let diag_call = AiToolCall::ExecCommand {
                command: ob_cmd.to_owned(),
                switch_action_id: Some("ops".into()),
                reason: "inspect rotated logs".into(),
            };
            let mut diag = panel.describe_run(&scope, id, &diag_call, true, cx);
            assert!(!diag.read_only && diag.diagnostic_script && !diag.local_bg);
            assert_eq!(
                diag.failed("后台命令执行超时，已终止。\n2026-12-29_09:45:47 observer.log", true),
                None
            );
            assert_eq!(
                diag.failed("后台命令输出超过上限，已终止。\nline", true),
                None
            );
            assert_eq!(diag.failed("", false), None);
            assert_eq!(
                diag.failed("ACTION_RESULT_UNKNOWN", true),
                Some(Hold::Unknown)
            );

            let mutate_call = AiToolCall::ExecCommand {
                command: "systemctl restart observer".into(),
                switch_action_id: Some("ops".into()),
                reason: "restart service".into(),
            };
            let mut mutate = panel.describe_run(&scope, id, &mutate_call, true, cx);
            assert!(!mutate.read_only && !mutate.diagnostic_script);
            assert_eq!(
                mutate.failed("后台命令执行超时，已终止。", true),
                Some(Hold::Unknown)
            );
            assert_eq!(mutate.failed("failed", false), Some(Hold::Failed));
        });
    });
}
