use super::*;
use crate::app::ai_settings::AiProviders;
use crate::theme::ThemeSkin;
use gpui_kit::{AppContext, TestAppContext, WeakEntity, Window, base::Root, test::TestWindowExt};

struct Harness {
    id: Uuid,
    busy: bool,
    state: CardState<'static>,
}

impl Render for Harness {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let owner = cx.weak_entity();
        let card = RestoreCard {
            id: self.id,
            busy: self.busy,
            state: match &self.state {
                CardState::Start(error) => CardState::Start(*error),
                CardState::Working(label) => CardState::Working(label),
                CardState::Review(id, diff) => CardState::Review(*id, diff),
                CardState::Restored(path) => CardState::Restored(path),
            },
            path: "/etc/app.conf",
            backup: "/etc/app.conf.bak",
            user: "deploy",
        };
        div().w(px(290.)).child(card.render(
            &KunTheme::for_skin(ThemeSkin::Paper),
            move |action, cx| {
                let _ = owner.update(cx, |view, cx| {
                    view.state = match action {
                        Action::Preview => {
                            CardState::Review(Uuid::new_v4(), "- port=81\n+ port=80")
                        }
                        Action::Cancel(nonce) => {
                            assert!(matches!(view.state, CardState::Review(id,_) if id==nonce));
                            CardState::Start(None)
                        }
                        Action::Apply(nonce) => {
                            assert!(matches!(view.state, CardState::Review(id,_) if id==nonce));
                            CardState::Restored("/etc/app.conf.2.bak")
                        }
                    };
                    cx.notify();
                });
            },
        ))
    }
}

#[gpui_kit::test]
fn restore_controls_require_an_explicit_review_and_disable_apply_on_conflict(
    cx: &mut TestAppContext,
) {
    cx.update(|app| {
        gpui_kit::init(app);
        app.set_reduce_motion(true);
    });
    let id = Uuid::new_v4();
    let key = |prefix: &str| SharedString::from(format!("ai-restore-{prefix}-{id}"));
    let mut panel = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|_| Harness {
            id,
            busy: false,
            state: CardState::Start(None),
        });
        panel = Some(view.clone());
        Root::new(view, window, cx)
    });
    let panel = panel.unwrap();
    cx.run_until_parked();
    cx.update(|window, app| {
        window.render_frame(app);
        assert!(window.find(key("preview")).visible());
        assert!(window.find_all(key("apply")).is_empty());
        window.click(key("preview"), app);
        window.render_frame(app);
        assert!(window.find(key("diff")).visible());
        assert!(window.find(key("apply")).visible());
        window.click(key("cancel"), app);
        window.render_frame(app);
        assert!(window.find_all(key("apply")).is_empty());
        window.click(key("preview"), app);
        panel.update(app, |p, cx| {
            p.busy = true;
            cx.notify();
        });
        window.render_frame(app);
        assert_eq!(window.find(key("apply")).disabled(), Some(true));
        window.click(key("apply"), app);
        assert!(matches!(panel.read(app).state, CardState::Review(..)));
        panel.update(app, |p, cx| {
            p.state = CardState::Start(Some("远端文件已不再是本次写入的版本，已阻止回滚。"));
            p.busy = false;
            cx.notify();
        });
        window.render_frame(app);
        assert!(window.find_all(key("apply")).is_empty());
        window.click(key("preview"), app);
        window.render_frame(app);
        window.click(key("apply"), app);
        window.render_frame(app);
        assert!(matches!(panel.read(app).state, CardState::Restored(_)));
        assert!(window.find_all(key("preview")).is_empty());
        assert!(window.find_all(key("apply")).is_empty());
    });
}

#[gpui_kit::test]
fn stopping_a_rollback_is_scope_bound_and_keeps_tracking_publication(cx: &mut TestAppContext) {
    cx.update(|app| {
        gpui_kit::init(app);
        app.set_global(AiProviders::default());
    });
    cx.add_empty_window().update(|window, app| {
        let panel = app.new(|cx| AiPanel::new(WeakEntity::new_invalid(), window, cx));
        panel.update(app, |panel, cx| {
            let cancel = Arc::new(AtomicBool::new(false));
            panel.copilot.rollback_job = Some(RollbackJob {
                scope: "conn:fixture".into(),
                turn: Uuid::new_v4(),
                item: Uuid::new_v4(),
                applying: true,
                cancel: cancel.clone(),
            });
            assert!(panel.busy());
            assert!(!panel.cancel_rollback(cx));
            assert!(!cancel.load(Ordering::Acquire));
            panel.copilot.active_scope = "conn:fixture".into();
            assert!(panel.copilot.is_active_turn_running());
            assert!(panel.abort_active_turn(cx));
            assert!(cancel.load(Ordering::Acquire));
            assert!(panel.copilot.is_active_turn_running());
            panel.copilot.rollback_job = None;
            assert!(!panel.busy());
        });
    });
}

#[gpui_kit::test]
fn a_late_write_ack_updates_only_its_archived_turn(cx: &mut TestAppContext) {
    use crate::terminal_workspace::ai::model::ToolRun;
    use kun_core::ai::AiToolResult;
    cx.update(|app| {
        gpui_kit::init(app);
        app.set_global(AiProviders::default());
    });
    cx.add_empty_window().update(|window, app| {
        let panel = app.new(|cx| AiPanel::new(WeakEntity::new_invalid(), window, cx));
        panel.update(app, |panel, cx| {
            let scope = panel.copilot.active_scope.clone();
            let mut turn = Turn::new_user_turn(
                "test".into(),
                None,
                vec![],
                None,
                None,
                vec![],
                AiExecutionChannel::BackgroundSsh,
            );
            let id = turn.id;
            let trace = Uuid::new_v4();
            turn.status = TurnStatus::Cancelled;
            turn.steps.push(TurnStep::Tool(ToolRun {
                info: Default::default(),
                id: trace,
                native_call: None,
                tool_name: "write_file".into(),
                title: "write".into(),
                command_or_target: "/etc/app.conf".into(),
                switched_user: None,
                state: ToolRunState::Cancelled,
                started_at: None,
                exit_code: None,
                duration_ms: None,
                output: "cancelled".into(),
                backup_path: None,
                expanded: false,
                compacted: false,
            }));
            panel.copilot.turns.push(turn);
            panel.start_new_ai_chat(window, cx);
            let result = AiToolResult {
                tool: "write_file".to_owned(),
                success: true,
                exit_code: Some(0),
                output: "written".to_owned(),
                switched_user: Some("deploy".into()),
                backup_path: Some("/etc/app.conf.bak".into()),
                rollback: None,
                duration_ms: 75,
            };
            panel.acknowledge_late_write(&scope, id, trace, &result, cx);
            assert!(panel.copilot.turns.is_empty());
            assert!(panel.copilot.executions.is_empty());
            let archived = &panel.copilot.archives[&scope][0].turns[0];
            assert_eq!(archived.status, TurnStatus::Cancelled);
            let TurnStep::Tool(run) = &archived.steps[0] else {
                panic!("missing write")
            };
            assert_eq!(run.state, ToolRunState::Succeeded);
            assert_eq!(run.backup_path.as_deref(), Some("/etc/app.conf.bak"));
            assert_eq!(run.switched_user.as_deref(), Some("deploy"));
        });
    });
}
