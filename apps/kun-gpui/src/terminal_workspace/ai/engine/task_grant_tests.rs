use super::*;
use crate::{
    terminal_view::{TerminalSessionStatus, TerminalView},
    terminal_workspace::{DetachedTerminal, ai::AiHost},
    theme::ThemeSkin,
};
use gpui_kit::{TestAppContext, WeakEntity, base::Root, test::TestWindowExt};

fn command(text: &str) -> AiToolCall {
    AiToolCall::ExecCommand {
        command: text.into(),
        switch_action_id: None,
        reason: String::new(),
    }
}

#[gpui_kit::test]
fn production_card_rechecks_edits_and_lets_the_user_revoke_task_access(cx: &mut TestAppContext) {
    cx.update(|app| {
        gpui_kit::init(app);
        app.set_global(AiProviders::default());
        app.set_reduce_motion(true);
    });
    let pane = cx.update(|app| {
        app.new(|cx| {
            let mut pane = TerminalView::new(
                "session-A".into(),
                "tab-A".into(),
                "production",
                Some("prod".into()),
                Arc::new(DetachedTerminal),
                ThemeSkin::Paper,
                14.,
                cx,
            );
            pane.status = TerminalSessionStatus::Active;
            pane
        })
    });
    let mut holder = None;
    let (_, cx) = cx.add_window_view(|window, app| {
        let panel = app.new(|cx| AiPanel::new(WeakEntity::new_invalid(), window, cx));
        panel.update(app, |panel, cx| {
            panel.bind_host(AiHost::terminal(Some(&pane), cx), window, cx);
            let scope = panel.copilot.active_scope.clone();
            panel.copilot.policy_mode = AiPolicyMode::Open;
            panel.copilot.production_guard = true;
            panel.copilot.channel = AiExecutionChannel::ForegroundPty;
            let turn = Turn::new_user_turn(
                "check".into(),
                None,
                vec![],
                None,
                None,
                vec![],
                panel.copilot.channel,
            );
            let id = turn.id;
            panel.copilot.turns.push(turn);
            panel.copilot.executions.insert(
                scope.clone(),
                ActiveExecution::new(
                    (&panel.copilot).into(),
                    id,
                    Some("prod".into()),
                    "production".into(),
                    true,
                    vec![],
                    TerminalTarget::capture(&pane, cx),
                ),
            );
            panel.begin_tool_call(
                scope,
                id,
                command("echo first"),
                Some("prod".into()),
                "production".into(),
                true,
                vec![],
                window,
                cx,
            );
        });
        holder = Some(panel.clone());
        Root::new(panel, window, app)
    });
    let panel = holder.unwrap();
    cx.run_until_parked();
    cx.update(|window, app| {
        window.render_frame(app);
        assert!(window.find("ai-tool-allow-session").visible());
        let (input, id, stale) = panel.read_with(app, |panel, _| {
            let pending = panel.copilot.pending_action.as_ref().unwrap();
            (
                pending.command_input.clone().unwrap(),
                pending.id,
                panel.copilot.executions["conn:prod"]
                    .grant_for(&pending.call)
                    .unwrap(),
            )
        });
        input.update(app, |input, cx| input.set_value("reboot", window, cx));
        panel.update(app, |panel, cx| {
            panel.approve_pending_tool(id, Some(stale), window, cx);
            assert!(panel.copilot.pending_action.is_some());
            assert!(panel.copilot.executions["conn:prod"].grants.is_empty());
        });
        window.render_frame(app);
        assert!(window.find_all("ai-tool-allow-session").is_empty());
        input.update(app, |input, cx| {
            input.set_value("echo approved", window, cx)
        });
    });
    cx.run_until_parked();
    cx.update(|window, app| {
        window.render_frame(app);
        window.click("ai-tool-allow-session", app);
        panel.update(app, |panel, cx| {
            assert!(panel.copilot.pending_action.is_none());
            let channel = panel.copilot.channel;
            let exec = panel.copilot.executions.get_mut("conn:prod").unwrap();
            assert!(exec.task_allows(channel, &command("echo next"), cx));
            assert!(!exec.task_allows(channel, &command("reboot"), cx));
            let TurnStep::Tool(run) = panel.copilot.turns[0].steps.last().unwrap() else {
                panic!()
            };
            assert_eq!(run.command_or_target, "echo approved");
            assert!(run.info.task_authorized);
        });
        window.render_frame(app);
        window.click("ai-shield", app);
    });
    cx.run_until_parked();
    cx.update(|window, app| {
        window.render_frame(app);
        window.click("ai-revoke-task-grants", app);
        panel.update(app, |panel, cx| {
            let exec = panel.copilot.executions.get_mut("conn:prod").unwrap();
            let call = command("echo next");
            let channel = AiExecutionChannel::ForegroundPty;
            assert!(exec.grants.is_empty());
            assert!(!exec.task_allows(channel, &call, cx));
            let grant = exec.grant_for(&call).unwrap();
            assert!(exec.authorize_task(channel, &call, &grant, cx));
            pane.update(cx, |v, cx| v.write_bytes(b"manual", cx));
            assert!(!exec.task_allows(channel, &call, cx));
            assert!(exec.grants.is_empty());
            assert!(panel.abort_active_turn(cx));
        });
    });
}

#[gpui_kit::test]
fn saved_host_grants_expire_on_replacement_and_are_never_persisted(cx: &mut TestAppContext) {
    use crate::persistence::DesktopRuntime;
    let dir = tempfile::tempdir().unwrap();
    let store = ConfigStore::at(dir.path().join("config.json"));
    let save = |login: &str| {
        let state = json!({"connections":[{"id":"prod","host":"prod.invalid","username":login}]});
        std::fs::write(store.path(), state.to_string()).unwrap();
    };
    save("first");
    cx.update(|app| {
        gpui_kit::init(app);
        app.set_global(DesktopRuntime::with_config(store.clone()));
        app.set_global(AiProviders::default());
    });
    cx.add_empty_window().update(|window, app| {
        let panel = app.new(|cx| AiPanel::new(WeakEntity::new_invalid(), window, cx));
        panel.update(app, |panel, cx| {
            let channel = AiExecutionChannel::BackgroundSsh;
            let mut profile = kun_proto::Connection {
                id: "prod".into(),
                host: "prod.invalid".into(),
                username: "first".into(),
                ..Default::default()
            };
            profile.marks.production = true;
            panel.bind_host(AiHost::ide(Some(&profile), None, cx), window, cx);
            let new_turn = || {
                let mut exec = ActiveExecution::new(
                    (&panel.copilot).into(),
                    Uuid::new_v4(),
                    Some(profile.id.clone()),
                    "prod".into(),
                    true,
                    vec![],
                    None,
                );
                exec.grant_host = panel.copilot.policy_memory.saved.clone();
                exec
            };
            let mut exec = new_turn();
            let call = command("curl http://127.0.0.1:48080/check");
            let grant = exec.grant_for(&call).unwrap();
            let before = std::fs::read(store.path()).unwrap();
            assert!(exec.authorize_task(channel, &call, &grant, cx));
            assert!(exec.task_allows(channel, &call, cx));
            assert!(!exec.task_allows(channel, &command("curl http://127.0.0.1:48080/other"), cx));
            let mut next = new_turn();
            assert!(!next.task_allows(channel, &call, cx));
            assert_eq!(before, std::fs::read(store.path()).unwrap());
            save("second");
            assert!(!next.authorize_task(channel, &call, &grant, cx));
            assert!(!exec.task_allows(channel, &call, cx));
            assert!(exec.grants.is_empty());
        });
    });
}
