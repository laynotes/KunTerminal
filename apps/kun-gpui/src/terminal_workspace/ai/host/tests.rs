use super::super::{ActiveExecution, Turn};
use super::*;
use crate::app::ai_settings::AiProviders;
use crate::terminal_view::TerminalSessionStatus;
use crate::terminal_workspace::DetachedTerminal;
use gpui_kit::{AppContext, TestAppContext};
use kun_core::ai::AiExecutionChannel;
use std::sync::Arc;

fn pane(cx: &mut App) -> Entity<TerminalView> {
    cx.new(|cx| {
        let mut view = TerminalView::new(
            "session-A".into(),
            "tab-A".into(),
            "Server A",
            Some("A".into()),
            Arc::new(DetachedTerminal),
            ThemeSkin::Paper,
            14.,
            cx,
        );
        view.status = TerminalSessionStatus::Active;
        view
    })
}

#[gpui_kit::test]
fn terminal_and_ide_share_only_the_same_connection(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_global(AiProviders::default());
    });
    cx.add_empty_window().update(|window, cx| {
        let terminal = pane(cx);
        let panel = cx.new(|cx| AiPanel::new(WeakEntity::new_invalid(), window, cx));
        panel.update(cx, |panel, cx| {
            let mut a = Connection {
                id: "A".into(),
                ..Default::default()
            };
            a.marks.production = true;
            let b = Connection {
                id: "B".into(),
                ..Default::default()
            };
            panel.bind_host(AiHost::terminal(Some(&terminal), cx), window, cx);
            let turn = Turn::new_user_turn(
                "first".into(),
                None,
                vec![],
                None,
                None,
                vec![],
                AiExecutionChannel::BackgroundSsh,
            );
            let id = turn.id;
            panel.copilot.turns.push(turn);
            panel
                .copilot
                .input
                .update(cx, |input, cx| input.set_value("draft A", window, cx));
            panel.copilot.attached_snippet = Some("output A".into());
            panel.copilot.executions.insert(
                "conn:A".into(),
                ActiveExecution::new(
                    (&panel.copilot).into(),
                    id,
                    Some(a.id.clone()),
                    "Server A".into(),
                    true,
                    vec![],
                    None,
                ),
            );

            panel
                .copilot
                .execution_mut("conn:A", id)
                .unwrap()
                .grants.fixture();
            panel.bind_host(AiHost::ide(Some(&a), None, cx), window, cx);
            assert!(panel.host.production);
            assert_eq!(panel.copilot.turns[0].id, id);
            assert!(panel.focused_pane_entity().is_none());

            panel.bind_host(AiHost::ide(Some(&b), Some(&terminal), cx), window, cx);
            assert_eq!(panel.copilot.active_scope, "conn:B");
            assert!(panel.focused_pane_entity().is_none());
            assert!(panel.copilot.turns.is_empty());
            assert!(panel.copilot.input.read(cx).value().is_empty());
            assert!(panel.copilot.attached_snippet.is_none());
            assert!(panel.copilot.execution("conn:B", id).is_none());
            assert!(!panel.abort_active_turn(cx));
            assert!(!panel.copilot.is_active_turn_running());
            assert!(panel.copilot.execution("conn:A", id).is_some());

            panel.bind_host(AiHost::terminal(Some(&terminal), cx), window, cx);
            assert_eq!(panel.copilot.input.read(cx).value().as_ref(), "draft A");
            assert_eq!(panel.copilot.attached_snippet.as_deref(), Some("output A"));
            assert!(!panel.copilot.execution("conn:A", id).unwrap().grants.is_empty());
            assert_eq!(panel.copilot.turns[0].id, id);
            assert!(panel.abort_active_turn(cx));
        });
    });
}

#[gpui_kit::test]
fn a_reconnected_terminal_cannot_inherit_pending_commands(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        let terminal = pane(cx);
        let target = TerminalTarget::capture(&terminal, cx).unwrap();
        assert_eq!(target.resolve(cx).as_ref(), Some(&terminal));
        terminal.update(cx, |view, _| view.session_id = "session-B".into());
        assert!(target.resolve(cx).is_none());
    });
}

#[gpui_kit::test]
fn terminal_selection_opens_the_owning_chat_preserving_draft_and_focus(cx: &mut TestAppContext) {
    use crate::terminal_view::AskAiSelection;
    use crate::terminal_workspace::{Drawer, TerminalWorkspace};
    use gpui_kit::{base::Root, test::TestWindowExt};
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
        cx.set_global(AiProviders::default());
    });
    let mut holder = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let workspace = cx.new(|cx| {
            let mut ws = TerminalWorkspace::new(
                Arc::new(kun_core::InProcessBackend::new()),
                ThemeSkin::Paper,
                14.,
                Default::default(),
                WeakEntity::new_invalid(),
                window,
                cx,
            );
            let terminal = pane(cx);
            ws.insert_tab(
                "tab-A".into(),
                terminal.clone(),
                "Server A".into(),
                window,
                cx,
            );
            ws.ai_panel.update(cx, |panel, cx| {
                panel.bind_host(AiHost::terminal(Some(&terminal), cx), window, cx);
                panel
                    .copilot
                    .input
                    .update(cx, |draft, cx| draft.set_value("draft A", window, cx));
                panel.bind_host(AiHost::terminal(None, cx), window, cx);
            });
            ws
        });
        holder = Some(workspace.clone());
        Root::new(workspace, window, cx)
    });
    let ws = holder.unwrap();
    cx.run_until_parked();
    let emit = |id: &str, cx: &mut App| {
        let source = ws.read(cx).focused_pane_entity().unwrap();
        source.update(cx, |_, cx| {
            cx.emit(AskAiSelection {
                session_id: id.into(),
                text: "connection refused".into(),
            })
        });
    };
    cx.update(|window, cx| {
        window.render_frame(cx);
        emit("replaced", cx);
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        assert_eq!(ws.read(cx).active_drawer(), None);
        emit("session-A", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        let ws = ws.read(cx);
        assert_eq!(ws.active_drawer(), Some(Drawer::Ai));
        let panel = ws.ai_panel.read(cx);
        assert_eq!(panel.copilot.active_scope, "conn:A");
        assert_eq!(
            panel.copilot.attached_snippet.as_deref(),
            Some("connection refused")
        );
        assert_eq!(panel.copilot.input.read(cx).value().as_ref(), "draft A");
        assert!(panel.copilot.turns.is_empty());
        assert!(panel.focus.contains_focused(window, cx));
        assert!(window.find("ai-clear-snippet").visible());
        window.click("ai-clear-snippet", cx);
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        assert!(
            ws.read(cx)
                .ai_panel
                .read(cx)
                .copilot
                .attached_snippet
                .is_none()
        );
    });
}

#[gpui_kit::test]
fn update_block_ignores_dormant_plans_and_unrun_approvals_but_blocks_live_work(
    cx: &mut TestAppContext,
) {
    use super::super::model::{InlinePlan, PlanPhase, TurnStatus};

    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_global(AiProviders::default());
    });
    cx.add_empty_window().update(|window, cx| {
        let panel = cx.new(|cx| AiPanel::new(WeakEntity::new_invalid(), window, cx));
        panel.update(cx, |panel, _cx| {
            // An unstarted Waiting/Paused plan proposal is a dormant UI card, not running work.
            let mut turn = Turn::new_user_turn(
                "plan".into(),
                None,
                vec![],
                None,
                None,
                vec![],
                AiExecutionChannel::BackgroundSsh,
            );
            turn.inline_plan = Some(InlinePlan::new("plan".into(), None, None, vec![]));
            // Production attaches a proposed plan on a completed model turn.
            turn.status = TurnStatus::Completed;
            let turn_id = turn.id;
            panel.copilot.turns.push(turn);
            assert!(panel.busy(), "legacy busy() still counts dormant plans");
            assert!(
                panel.update_block_reason().is_none(),
                "an unstarted Waiting plan proposal must not block updates"
            );

            panel.copilot.turns[0].inline_plan.as_mut().unwrap().phase = PlanPhase::Paused;
            assert!(panel.update_block_reason().is_none());

            // An actively running plan step must block updates even though turn.status is Completed.
            panel.copilot.turns[0].inline_plan.as_mut().unwrap().phase = PlanPhase::Running;
            let reason = panel
                .update_block_reason()
                .expect("PlanPhase::Running in active scope must block update");
            assert!(crate::i18n::error(reason).contains("AI"));
            panel.copilot.turns[0].inline_plan.as_mut().unwrap().phase = PlanPhase::Completed;
            assert!(panel.update_block_reason().is_none());

            // A running plan step in a background saved scope must also block updates.
            let mut bg_turn = Turn::new_user_turn(
                "bg-plan".into(),
                None,
                vec![],
                None,
                None,
                vec![],
                AiExecutionChannel::BackgroundSsh,
            );
            bg_turn.status = TurnStatus::Completed;
            let mut bg_plan = InlinePlan::new("bg-plan".into(), None, None, vec![]);
            bg_plan.phase = PlanPhase::Running;
            bg_turn.inline_plan = Some(bg_plan);
            let mut bg_scope = super::super::SavedScopeState::default();
            bg_scope.turns.push(bg_turn);
            panel
                .copilot
                .saved_scopes
                .insert("conn:bg".into(), bg_scope);
            assert!(
                panel.update_block_reason().is_some(),
                "PlanPhase::Running in a background scope must block update"
            );
            panel.copilot.saved_scopes.clear();
            assert!(panel.update_block_reason().is_none());

            // A live running turn status blocks with a specific reason.
            panel.copilot.turns[0].status = TurnStatus::RunningTool;
            assert!(panel.update_block_reason().is_some());
            panel.copilot.turns[0].status = TurnStatus::Completed;
            assert!(panel.update_block_reason().is_none());

            // Live execution handles block even in a non-active background scope.
            panel.copilot.executions.insert(
                "conn:hidden".into(),
                ActiveExecution::new(
                    (&panel.copilot).into(),
                    turn_id,
                    Some("hidden".into()),
                    "Hidden host".into(),
                    false,
                    vec![],
                    None,
                ),
            );
            assert!(
                panel.update_block_reason().is_some(),
                "live execution in a background scope must block update"
            );
            panel.copilot.executions.clear();
            assert!(panel.update_block_reason().is_none());
        });
    });
}
