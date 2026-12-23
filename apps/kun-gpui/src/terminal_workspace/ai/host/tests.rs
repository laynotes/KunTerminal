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
            panel.copilot.session_allow_ro_priv = true;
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
            assert!(!panel.copilot.session_allow_ro_priv);
            assert!(!panel.abort_active_turn(cx));
            assert!(!panel.copilot.is_active_turn_running());
            assert!(panel.copilot.execution("conn:A", id).is_some());

            panel.bind_host(AiHost::terminal(Some(&terminal), cx), window, cx);
            assert_eq!(panel.copilot.input.read(cx).value().as_ref(), "draft A");
            assert_eq!(panel.copilot.attached_snippet.as_deref(), Some("output A"));
            assert!(panel.copilot.session_allow_ro_priv);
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
