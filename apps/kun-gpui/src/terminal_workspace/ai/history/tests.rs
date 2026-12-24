use super::super::{
    AiHost,
    model::{InlinePlan, PlanPhase, ToolRun, ToolRunState, TurnStatus, TurnStep},
};
use super::*;
use crate::{app::ai_settings::AiProviders, theme::KunTheme};
use gpui_kit::{TestAppContext, WeakEntity, base::Root, test::TestWindowExt};
use kun_core::{
    ConfigStore,
    ai::{AiExecutionChannel, Attachment, SuggestedCommand},
};
use kun_proto::Connection;

fn turn(text: &str) -> Turn {
    let mut turn = Turn::new_user_turn(
        text.into(),
        None,
        vec![],
        None,
        None,
        vec![],
        AiExecutionChannel::BackgroundSsh,
    );
    turn.final_answer = Some(format!("Reply to {text}"));
    turn.status = TurnStatus::Completed;
    turn
}

fn host(id: &str, cx: &App) -> AiHost {
    AiHost::ide(
        Some(&Connection {
            id: id.into(),
            name: id.into(),
            ..Default::default()
        }),
        None,
        cx,
    )
}

fn setup(cx: &mut TestAppContext) -> (tempfile::TempDir, ConfigStore) {
    let root = tempfile::tempdir().unwrap();
    let store = ConfigStore::at(root.path().join("config.json"));
    cx.update(|app| {
        gpui_kit::init(app);
        app.set_global(DesktopRuntime::with_config(store.clone()));
        app.set_global(AiProviders::default());
        app.set_reduce_motion(true);
    });
    (root, store)
}

#[test]
fn transcript_keeps_the_redacted_record_and_never_rearms_work() {
    let mut t = turn("password=demo999");
    t.status = TurnStatus::WaitingApproval;
    t.quotes.push("hello".into());
    t.supplements.push(super::super::quote::Supplement {
        text: "only inspect".into(),
        file: None,
        quotes: vec!["first".into()],
    });
    t.images = vec![Attachment {
        name: "test.png".into(),
        data_url: "raw-image-never-save".into(),
    }]
    .into();
    t.inline_plan = Some(InlinePlan::new(
        "plan".into(),
        Some("pane".into()),
        Some("different-session".into()),
        vec![SuggestedCommand {
            command: "echo test".into(),
            description: "step".into(),
        }],
    ));
    t.compacted = true;
    let log = "工具输出\n".repeat(1000);
    t.steps.push(TurnStep::Tool(ToolRun {
        info: Default::default(),
        id: Uuid::new_v4(),
        native_call: None,
        tool_name: "exec_command".into(),
        title: "read".into(),
        command_or_target: "pwd".into(),
        switched_user: None,
        state: ToolRunState::Running,
        started_at: Some(Instant::now()),
        exit_code: None,
        duration_ms: None,
        output: log.clone(),
        backup_path: None,
        expanded: true,
        compacted: true,
    }));
    let json = Transcript::capture(&[t]).encode().unwrap();
    let raw = json.to_string();
    for forbidden in [
        "demo999",
        "raw-image-never-save",
        "different-session",
        "native_call",
        "started_at",
        "rollback",
        "grants",
    ] {
        assert!(!raw.contains(forbidden), "{forbidden}");
    }
    let t = Transcript::decode(json).unwrap().restore().pop().unwrap();
    assert!(t.compacted && !t.has_running_tool() && t.images.is_empty());
    assert!(t.needs_reattachment);
    assert_eq!(t.status, TurnStatus::Interrupted);
    assert_eq!(t.quotes, ["hello"]);
    assert_eq!(t.supplements[0].text, "only inspect");
    assert_eq!(t.supplements[0].quotes, ["first"]);
    let plan = t.inline_plan.unwrap();
    assert_eq!(plan.phase, PlanPhase::Cancelled);
    assert!(plan.running_terminal.is_none() && !plan.pending());
    let TurnStep::Tool(tool) = &t.steps[0] else {
        panic!()
    };
    assert!(tool.compacted);
    assert_eq!(tool.output, log);
    assert_eq!(tool.state, ToolRunState::Cancelled);
}

#[test]
fn worker_flushes_the_final_snapshot_on_close() {
    let dir = tempfile::tempdir().unwrap();
    let store = ConfigStore::at(dir.path().join("config.json"));
    let (worker, rx) = Worker::start(store.clone()).unwrap();
    let mut item = summary(&[turn("hello")], None);
    for i in 0..12 {
        let previous = (i > 0).then_some(item.updated_ms);
        item.updated_ms += 1;
        assert!(worker.send(Request {
            scope: "conn:a".into(),
            generation: i,
            action: Job::Save(
                item.clone(),
                Transcript::capture(&[turn(&format!("message {i}"))]),
                100,
                previous
            )
        }));
    }
    drop(worker);
    assert!(rx.is_empty());
    let payload = store.load_ai_chat("conn:a", item.id).unwrap().unwrap();
    let turns = Transcript::decode(payload).unwrap().restore();
    assert_eq!(turns[0].user_prompt, "message 11");
}

#[gpui_kit::test]
fn restart_restores_only_the_right_host_and_supports_rename_reopen_delete(cx: &mut TestAppContext) {
    let (_dir, store) = setup(cx);
    let first = cx.add_empty_window();
    first.update(|window, app| {
        let panel = app.new(|cx| AiPanel::new(WeakEntity::new_invalid(), window, cx));
        panel.update(app, |panel, cx| {
            panel.bind_host(host("a", cx), window, cx);
            panel.copilot.turns.push(turn("first"));
            panel.checkpoint_chat("conn:a", cx);
            panel.start_new_ai_chat(window, cx);
            panel.copilot.turns.push(turn("second"));
            panel.checkpoint_chat("conn:a", cx);
            panel.bind_host(host("b", cx), window, cx);
            panel.copilot.turns.push(turn("unrelated"));
            panel.checkpoint_chat("conn:b", cx);
        });
    });
    assert_eq!(store.list_ai_chats("conn:a").unwrap().len(), 2);
    let mut view = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let panel = cx.new(|cx| {
            let mut panel = AiPanel::new(WeakEntity::new_invalid(), window, cx);
            panel.mount(host("a", cx), 340., &KunTheme::light(), false, window, cx);
            panel
        });
        view = Some(panel.clone());
        Root::new(panel, window, cx)
    });
    let panel = view.unwrap();
    cx.run_until_parked();
    cx.update(|window, app| {
        let state = &panel.read(app).copilot;
        assert!(state.executions.is_empty() && state.outbox.is_empty());
        assert_eq!(state.turns[0].user_prompt, "second");
        window.render_frame(app);
        window.click("ai-history", app);
    });
    cx.run_until_parked();
    cx.update(|window, app| {
        window.render_frame(app);
        assert!(window.find("ai-history-list").visible());
        window.click(("ai-chat-rename", 1usize), app);
        window.render_frame(app);
        let name = panel.read(app).copilot.history.name.clone();
        name.update(app, |input, cx| input.set_value("部署记录", window, cx));
        window.click("ai-chat-save", app);
    });
    cx.run_until_parked();
    cx.update(|window, app| {
        let search = panel.read(app).copilot.history.search.clone();
        search.update(app, |input, cx| input.set_value("部署", window, cx));
        window.render_frame(app);
        assert!(window.find_all(("ai-hist", 1usize)).is_empty());
        window.click(("ai-hist", 0usize), app);
    });
    cx.run_until_parked();
    cx.update(|window, app| {
        panel.update(app, |panel, cx| {
            assert_eq!(panel.copilot.turns[0].user_prompt, "first");
            assert_eq!(
                panel.copilot.turns[0].final_answer.as_deref(),
                Some("Reply to first")
            );
            panel.copilot.turns.push(turn("follow up"));
            panel.checkpoint_chat("conn:a", cx);
        });
        let rows = store.list_ai_chats("conn:a").unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].title, "部署记录");
        assert_eq!(
            store.load_ai_chat("conn:a", rows[0].id).unwrap().unwrap()["turns"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        window.render_frame(app);
        window.click("ai-history", app);
    });
    cx.run_until_parked();
    cx.update(|window, app| {
        window.render_frame(app);
        window.click(("ai-chat-delete", 0usize), app);
        window.render_frame(app);
        assert_eq!(store.list_ai_chats("conn:a").unwrap().len(), 2);
        window.click("ai-chat-confirm-delete", app);
        assert_eq!(store.list_ai_chats("conn:a").unwrap().len(), 1);
        assert_eq!(store.list_ai_chats("conn:b").unwrap()[0].title, "unrelated");
        assert!(panel.read(app).copilot.turns.is_empty());
    });
}

#[gpui_kit::test]
fn local_history_survives_new_pane_ids_without_copying_live_chats(cx: &mut TestAppContext) {
    let (_dir, store) = setup(cx);
    let chat = turn("本机安装");
    let item = summary(std::slice::from_ref(&chat), None);
    let payload = Transcript::capture(&[chat]).encode().unwrap();
    store
        .save_ai_chat(storage_scope("pane:old"), &item, &payload, 100, None)
        .unwrap();
    let window = cx.add_empty_window();
    let mut panel = None;
    window.update(|window, app| {
        let entity = app.new(|cx| AiPanel::new(WeakEntity::new_invalid(), window, cx));
        entity.update(app, |panel, cx| {
            panel.copilot.active_scope = "pane:first".into();
            panel.copilot.history.mount("pane:first", window, cx);
        });
        panel = Some(entity);
    });
    let panel = panel.unwrap();
    window.run_until_parked();
    window.update(|window, app| {
        panel.update(app, |panel, cx| {
            assert_eq!(panel.copilot.turns[0].user_prompt, "本机安装");
            panel.copilot.turns.clear();
            panel.copilot.active_scope = "pane:second".into();
            panel.copilot.history.mount("pane:second", window, cx);
        });
    });
    window.run_until_parked();
    window.update(|_, app| {
        let p = panel.read(app);
        assert!(p.copilot.turns.is_empty());
        assert_eq!(p.history_items(app).len(), 1);
        assert_eq!(p.history_items(app)[0].id, item.id);
    });
}

#[gpui_kit::test]
fn no_restore_keeps_history_searchable_and_off_means_no_new_writes(cx: &mut TestAppContext) {
    let (_dir, store) = setup(cx);
    let mut chat = turn("first");
    chat.final_answer = Some(format!("{} DeepSearchNeedle", "log ".repeat(500)));
    let turns = vec![chat, turn("second")];
    let item = summary(&turns, None);
    let payload = Transcript::capture(&turns).encode().unwrap();
    store
        .save_ai_chat("conn:a", &item, &payload, 100, None)
        .unwrap();
    store
        .update_ai_context(|s| {
            s.auto_save = false;
            s.restore_last = false;
        })
        .unwrap();
    cx.update(|app| AiProviders::init(&store.load_readonly(), app));
    let window = cx.add_empty_window();
    let mut panel = None;
    window.update(|window, app| {
        let entity = app.new(|cx| AiPanel::new(WeakEntity::new_invalid(), window, cx));
        entity.update(app, |panel, cx| {
            panel.bind_host(host("a", cx), window, cx);
        });
        panel = Some(entity);
    });
    let panel = panel.unwrap();
    window.run_until_parked();
    window.update(|window, app| {
        panel.update(app, |panel, cx| {
            assert!(panel.copilot.turns.is_empty());
            panel.copilot.sub_drawer = Some(SubDrawer::History);
            panel.copilot.history.search.update(cx, |field, cx| {
                field.set_value("deepsearchneedle", window, cx)
            });
            panel.search_chats(cx);
        });
    });
    window.run_until_parked();
    window.executor().advance_clock(Duration::from_millis(300));
    window.run_until_parked();
    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            assert_eq!(panel.history_items(cx), [item.clone()]);
            panel.copilot.turns.push(turn("not on disk"));
            panel.checkpoint_chat("conn:a", cx);
            assert_eq!(store.list_ai_chats("conn:a").unwrap(), [item]);
        });
    });
}

#[gpui_kit::test]
fn retention_keeps_the_newest_chat_and_stale_loads_cannot_replace_a_new_turn(
    cx: &mut TestAppContext,
) {
    let (_dir, store) = setup(cx);
    store.update_ai_context(|s| s.history_limit = 1).unwrap();
    cx.update(|app| AiProviders::init(&store.load_readonly(), app));
    let window = cx.add_empty_window();
    let mut holder = None;
    window.update(|window, app| {
        let entity = app.new(|cx| AiPanel::new(WeakEntity::new_invalid(), window, cx));
        entity.update(app, |panel, cx| {
            panel.bind_host(host("a", cx), window, cx);
            for i in 0..4 {
                panel.start_new_ai_chat(window, cx);
                panel.copilot.turns.push(turn(&format!("chat {i}")));
                panel.checkpoint_chat("conn:a", cx);
            }
        });
        holder = Some(entity);
    });
    window.run_until_parked();
    let panel = holder.unwrap();
    window.update(|_, app| {
        let state = &panel.read(app).copilot;
        assert_eq!(state.turns[0].user_prompt, "chat 3");
        assert!(state.archives["conn:a"].is_empty());
        assert_eq!(state.history.scopes["conn:a"].saved.len(), 1);
        let items = store.list_ai_chats("conn:a").unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "chat 3");
    });
}

#[test]
fn failed_save_chain_cannot_replace_a_concurrent_writers_newer_chat() {
    let dir = tempfile::tempdir().unwrap();
    let store = ConfigStore::at(dir.path().join("config.json"));
    let (worker, rx) = Worker::start(store.clone()).unwrap();
    let mut item = summary(&[turn("existing")], None);
    item.updated_ms = 2;
    store
        .save_ai_chat(
            "conn:a",
            &item,
            &serde_json::json!("another window"),
            100,
            None,
        )
        .unwrap();
    let write = |previous| {
        let mut next = item.clone();
        next.updated_ms = previous + 1;
        assert!(worker.send(Request {
            scope: "conn:a".into(),
            generation: previous as u64,
            action: Job::Save(
                next,
                Transcript::capture(&[turn("late")]),
                100,
                Some(previous)
            )
        }));
    };
    write(1);
    assert!(rx.recv_blocking().unwrap().result.is_err());
    write(2);
    drop(worker);
    assert_eq!(
        store.load_ai_chat("conn:a", item.id).unwrap().unwrap(),
        "another window"
    );
}
