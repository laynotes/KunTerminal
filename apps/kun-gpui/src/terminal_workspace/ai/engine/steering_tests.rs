use super::*;
use gpui_kit::{TestAppContext, WeakEntity, base::Root, test::TestWindowExt};
use std::cell::RefCell;

// Keep the old stream's sender alive to exercise late, pre-buffered events.
pub(super) struct Streams {
    runtime: tokio::runtime::Runtime,
    requests: RefCell<Vec<(ChatRequest, async_channel::Sender<StreamEvent>)>>,
}
impl gpui_kit::Global for Streams {}
impl Streams {
    pub(super) fn open(
        &self,
        request: ChatRequest,
    ) -> (
        tokio::task::AbortHandle,
        async_channel::Receiver<StreamEvent>,
    ) {
        let (tx, rx) = async_channel::unbounded();
        self.requests.borrow_mut().push((request, tx));
        (
            self.runtime
                .spawn(std::future::pending::<()>())
                .abort_handle(),
            rx,
        )
    }
}

fn mounted(
    cx: &mut TestAppContext,
) -> (gpui_kit::Entity<AiPanel>, &mut gpui_kit::VisualTestContext) {
    cx.update(|app| {
        gpui_kit::init(app);
        let mut catalog = AiProviders::default();
        catalog.current.mode = "openai".into();
        app.set_global(catalog);
        app.set_global(Streams {
            runtime: tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap(),
            requests: Default::default(),
        });
        app.set_reduce_motion(true);
    });
    let mut holder = None;
    let (_, cx) = cx.add_window_view(|window, app| {
        let panel = app.new(|cx| AiPanel::new(WeakEntity::new_invalid(), window, cx));
        holder = Some(panel.clone());
        Root::new(panel, window, app)
    });
    (holder.unwrap(), cx)
}

#[gpui_kit::test]
fn selected_message_steers_the_same_turn_and_obsolete_stream_cannot_finish_it(
    cx: &mut TestAppContext,
) {
    let (panel, cx) = mounted(cx);
    let id = cx.update(|window, app| {
        panel.update(app, |ws, cx| {
            ws.quote_text("line one\nline two", window, cx);
            for text in ["check space", "later", "only check Downloads"] {
                ws.copilot
                    .input
                    .update(cx, |input, cx| input.set_value(text, window, cx));
                ws.send_ai_message(window, cx);
            }
            assert_eq!(ws.copilot.outbox.len(), 2);
            ws.copilot
                .input
                .update(cx, |input, cx| input.set_value("unsent", window, cx));
            ws.copilot.turns[0].id
        })
    });
    cx.run_until_parked();
    cx.update(|window, app| {
        window.render_frame(app);
        assert!(window.find(("ai-sent-quote", 0usize)).visible());
        window.click(("ai-send-now", 1usize), app);
        let calls = app.global::<Streams>().requests.borrow();
        assert_eq!(calls.len(), 2);
        let request = &calls[1].0;
        assert!(request.prompt.contains("> line one\n> line two"));
        assert!(
            request.prompt.contains("check space")
                && request.prompt.contains("only check Downloads")
        );
        assert!(!request.prompt.contains("later") && request.history.is_empty());
        calls[0]
            .1
            .try_send(StreamEvent::Done(Reply {
                text: "obsolete".into(),
                ..Default::default()
            }))
            .unwrap();
        calls[1]
            .1
            .try_send(StreamEvent::Delta("fresh".into()))
            .unwrap();
    });
    cx.run_until_parked();
    cx.update(|window, app| {
        let state = &panel.read(app).copilot;
        assert_eq!(state.turns.len(), 1);
        assert_eq!(state.turns[0].id, id);
        assert_eq!(state.turns[0].streaming_text, "fresh");
        assert!(state.turns[0].final_answer.is_none());
        assert!(state.quotes.is_empty());
        assert_eq!(state.input.read(app).value().as_ref(), "unsent");
        assert_eq!(state.outbox.len(), 1);
        window.render_frame(app);
        assert!(window.find(("ai-supplement", 0usize)).visible());
        window.click(("ai-send-now", 0usize), app);
        assert!(panel.read(app).copilot.outbox.is_empty());
        let calls = app.global::<Streams>().requests.borrow();
        assert!(calls[2].0.prompt.contains("later"));
        assert!(calls[2].0.context.contains("fresh"));
        assert!(!calls[2].0.context.contains("obsolete"));
        calls[2]
            .1
            .try_send(StreamEvent::Done(Reply {
                text: "finished".into(),
                ..Default::default()
            }))
            .unwrap();
    });
    cx.run_until_parked();
    cx.update(|_, app| {
        let state = &panel.read(app).copilot;
        assert_eq!(state.turns[0].final_answer.as_deref(), Some("finished"));
        assert_eq!(state.turns.len(), 1);
        assert!(!state.is_active_turn_running());
    });
}

#[gpui_kit::test]
fn steering_preserves_running_command_and_invalidates_unapproved_batch(cx: &mut TestAppContext) {
    use super::super::AiHost;
    use kun_core::ai::ToolRequest;
    let (panel, cx) = mounted(cx);
    let cancel = Arc::new(AtomicBool::new(false));
    let trace = Uuid::new_v4();
    let host = kun_proto::Connection {
        id: "test".into(),
        ..Default::default()
    };
    let (scope, id) = cx.update(|window, app| {
        panel.update(app, |ws, cx| {
            ws.bind_host(AiHost::ide(Some(&host), None, cx), window, cx);
            let scope = ws.copilot.active_scope.clone();
            let mut prior = Turn::new_user_turn(
                "earlier question".into(),
                None,
                vec![],
                None,
                None,
                vec![],
                AiExecutionChannel::BackgroundSsh,
            );
            prior.status = TurnStatus::Completed;
            prior.final_answer = Some("prior answer".into());
            ws.copilot.turns.push(prior);
            let mut turn = Turn::new_user_turn(
                "check disk".into(),
                None,
                vec![],
                None,
                None,
                vec![],
                AiExecutionChannel::BackgroundSsh,
            );
            let id = turn.id;
            turn.status = TurnStatus::RunningTool;
            turn.attached_snippet = Some("original selection".into());
            turn.quotes.push("previous quote".into());
            turn.steps.push(TurnStep::Tool(ToolRun {
                id: trace,
                tool_name: "exec_command".into(),
                title: "inspect".into(),
                command_or_target: "df -h".into(),
                state: ToolRunState::Running,
                started_at: None,
                exit_code: None,
                duration_ms: None,
                output: String::new(),
                switched_user: None,
                backup_path: None,
                expanded: false,
                compacted: false,
                info: Default::default(),
                native_call: None,
            }));
            ws.copilot.turns.push(turn);
            let mut exec = ActiveExecution::new(
                (&ws.copilot).into(),
                id,
                Some(host.id.clone()),
                "test".into(),
                false,
                vec![],
                None,
            );
            exec.active_trace_id = Some(trace);
            exec.tool_cancel = Some(cancel.clone());
            exec.grants.fixture();
            exec.tool_queue.push_back(ToolRequest {
                call: AiToolCall::ExecCommand {
                    command: "echo old".into(),
                    reason: String::new(),
                    switch_action_id: None,
                },
                native: None,
                remaining_steps: vec![],
            });
            ws.copilot.executions.insert(scope.clone(), exec);
            ws.send_quick_prompt("summarize only", window, cx);
            (scope, id)
        })
    });
    cx.run_until_parked();
    cx.update(|window, app| {
        window.render_frame(app);
        window.click(("ai-send-now", 0usize), app);
        panel.update(app, |ws, cx| {
            let exec = ws.copilot.execution_mut(&scope, id).unwrap();
            assert!(exec.steering_pending && exec.tool_queue.is_empty() && exec.grants.is_empty());
            assert_eq!(exec.active_trace_id, Some(trace));
            assert!(!cancel.load(Ordering::Acquire));
            assert!(cx.global::<Streams>().requests.borrow().is_empty());
            // Simulate the completion boundary without running a command or writing audit data.
            exec.active_trace_id = None;
            exec.tool_cancel = None;
            let TurnStep::Tool(run) = &mut ws.copilot.turns[1].steps[0] else {
                unreachable!()
            };
            run.state = ToolRunState::Succeeded;
            run.output = "disk-result".into();
            ws.run_next_queued_tool(scope.clone(), id, window, cx);
            let calls = cx.global::<Streams>().requests.borrow();
            assert_eq!(calls.len(), 1);
            let history = &calls[0].0.history;
            for text in [
                "earlier question",
                "prior answer",
                "check disk",
                "previous quote",
                "summarize only",
            ] {
                assert!(
                    history.iter().any(|m| m.content.contains(text)),
                    "missing {text}"
                );
            }
            assert!(calls[0].0.context.contains("original selection"));
            assert!(history.iter().any(|m| m.content.contains("disk-result")));
            assert!(history.iter().all(|m| !m.content.contains("echo old")));
            drop(calls);
            assert!(ws.abort_active_turn(cx));
        });
    });
}

#[gpui_kit::test]
fn steering_withdraws_the_old_approval_without_running_it(cx: &mut TestAppContext) {
    use super::super::AiHost;
    let (panel, cx) = mounted(cx);
    let old = cx.update(|window, app| {
        panel.update(app, |ws, cx| {
            let host = kun_proto::Connection {
                id: "test".into(),
                ..Default::default()
            };
            ws.bind_host(AiHost::ide(Some(&host), None, cx), window, cx);
            let scope = ws.copilot.active_scope.clone();
            let turn = Turn::new_user_turn(
                "inspect".into(),
                None,
                vec![],
                None,
                None,
                vec![],
                AiExecutionChannel::BackgroundSsh,
            );
            let id = turn.id;
            ws.copilot.turns.push(turn);
            let mut exec = ActiveExecution::new(
                (&ws.copilot).into(),
                id,
                Some(host.id.clone()),
                "test".into(),
                false,
                vec![],
                None,
            );
            exec.policy.mode = AiPolicyMode::Strict;
            ws.copilot.executions.insert(scope.clone(), exec);
            ws.begin_tool_call(
                scope,
                id,
                AiToolCall::ExecCommand {
                    command: "echo first".into(),
                    switch_action_id: None,
                    reason: String::new(),
                },
                Some(host.id),
                "test".into(),
                false,
                vec![],
                window,
                cx,
            );
            ws.send_quick_prompt("explain instead", window, cx);
            ws.copilot.pending_action.as_ref().unwrap().id
        })
    });
    cx.run_until_parked();
    cx.update(|window, app| {
        window.render_frame(app);
        window.click(("ai-send-now", 0usize), app);
        panel.update(app, |ws, cx| {
            assert!(ws.copilot.pending_action.is_none() && ws.copilot.pending_turn_id.is_none());
            assert!(ws.take_pending_tool(old).is_none());
            assert!(ws.copilot.turns[0].steps.is_empty());
            assert!(
                cx.global::<Streams>().requests.borrow()[0]
                    .0
                    .prompt
                    .contains("explain instead")
            );
            assert!(ws.abort_active_turn(cx));
        });
    });
}

#[gpui_kit::test]
fn replan_preserves_open_policy_and_late_tools_respect_read_only(cx: &mut TestAppContext) {
    use super::super::{AiHost, activity::Hold};
    use kun_core::ai::ToolRequest;
    let (panel, cx) = mounted(cx);
    cx.update(|window, app| {
        panel.update(app, |ws, cx| {
            let host = kun_proto::Connection {
                id: "test".into(),
                ..Default::default()
            };
            ws.bind_host(AiHost::ide(Some(&host), None, cx), window, cx);
            let scope = ws.copilot.active_scope.clone();
            ws.edit_policy(&scope, |p| p.set_mode(AiPolicyMode::Open), cx);
            ws.send_quick_prompt("inspect", window, cx);
            let id = ws.copilot.turns[0].id;
            ws.stop_dependent_steps(&scope, id, Some(Hold::Unknown));
            assert!(ws.pause_at_boundary(&scope, id, cx));
        });
        window.render_frame(app);
        window.click(("ai-task-resume", 0usize), app);
        panel.update(app, |ws, cx| {
            let scope = ws.copilot.active_scope.clone();
            assert_eq!(
                ws.copilot.executions[&scope].policy.mode,
                AiPolicyMode::Open
            );
            ws.edit_policy(&scope, |p| p.set_mode(AiPolicyMode::ReadOnly), cx);
        });
        let calls = app.global::<Streams>().requests.borrow();
        assert_eq!(calls.len(), 2);
        assert!(calls[1].0.enable_tools);
        calls[1]
            .1
            .try_send(StreamEvent::Done(Reply {
                tool_calls: vec![ToolRequest {
                    call: AiToolCall::ExecCommand {
                        command: "pwd".into(),
                        switch_action_id: None,
                        reason: String::new(),
                    },
                    native: None,
                    remaining_steps: vec![],
                }],
                ..Default::default()
            }))
            .unwrap();
    });
    cx.run_until_parked();
    cx.update(|_, app| {
        let state = &panel.read(app).copilot;
        assert!(state.pending_action.is_none());
        assert_eq!(state.turns[0].tool_count(), 0);
        let calls = app.global::<Streams>().requests.borrow();
        assert_eq!(calls.len(), 3);
        assert!(!calls[2].0.enable_tools);
    });
}
