use super::super::model::{
    ToolRun, ToolRunState, TurnStep, build_llm_history, compact_turns_outputs,
};
use super::*;
use kun_core::ai::ChatRequest;

fn question(prompt: &str) -> Turn {
    Turn::new_user_turn(
        prompt.into(),
        None,
        vec![],
        None,
        None,
        vec![],
        AiExecutionChannel::BackgroundSsh,
    )
}

fn with_output(output: &str) -> Turn {
    let mut turn = question("inspect node");
    turn.steps.push(TurnStep::Tool(ToolRun {
        info: Default::default(),
        native_call: None,
        id: Uuid::new_v4(),
        tool_name: "exec_command".into(),
        title: "inspect".into(),
        command_or_target: "journalctl".into(),
        switched_user: None,
        state: ToolRunState::Succeeded,
        started_at: None,
        exit_code: Some(0),
        duration_ms: Some(200),
        output: output.into(),
        backup_path: None,
        expanded: false,
        compacted: false,
    }));
    turn
}

fn output(turn: &Turn) -> &ToolRun {
    let TurnStep::Tool(run) = &turn.steps[0] else {
        panic!()
    };
    run
}

#[test]
fn ring_counts_only_projected_messages_and_reports_previous_usage_separately() {
    let mut old = with_output(&"old".repeat(1_000));
    old.final_answer = Some("answer".repeat(1_000));
    let mut turn = with_output(&"日志".repeat(3_000));
    turn.last_usage = Some(TokenUsage {
        prompt_tokens: 80_000,
        completion_tokens: 20,
        total_tokens: 80_020,
    });
    let settings = AiContextSettings {
        history_turns: Some(1),
        ..Default::default()
    };
    let budget = Budget::new("deepseek-v4-flash", &settings);
    let base = Costs {
        system: 500,
        chat: 40,
        tools: 0,
        environment: 12,
    };
    let used = ContextUsage::estimate(&[old, turn.clone()], None, budget, &settings, base);
    let costs = used.costs;
    assert_eq!(
        costs.total(),
        costs.system + costs.tools + costs.chat + costs.environment
    );
    assert_eq!(
        costs.total(),
        ContextUsage::estimate(&[turn.clone()], None, budget, &settings, base)
            .costs
            .total()
    );
    assert_eq!(used.measured.unwrap().total_tokens, 80_020);
    assert!(costs.total() < 10_000 && used.can_compact);
    assert_eq!(window_label(budget.window), "1M");
    assert_eq!(count(1_047_576), "1,047,576");

    assert!(compact_turns_outputs(std::slice::from_mut(&mut turn), None, budget, true) > 0);
    let after = ContextUsage::estimate(&[turn.clone()], None, budget, &settings, base);
    assert!(after.costs.total() < costs.total());
    assert_eq!(after.measured, used.measured);
    assert!(!after.can_compact);
    assert_eq!(output(&turn).output, "日志".repeat(3_000));
    assert_eq!(
        compact_turns_outputs(std::slice::from_mut(&mut turn), None, budget, true),
        0
    );
}

#[test]
fn automatic_compaction_uses_projected_request_pressure_and_retains_latest_result() {
    let raw = format!("start\n{}\nend", "日志".repeat(2_000));
    let mut turn = with_output(&raw);
    let id = turn.id;
    let mut settings = AiContextSettings {
        window_tokens: Some(1_024),
        tool_budget_chars: Some(6_000),
        auto_compact: false,
        ..Default::default()
    };
    let request = ChatRequest::default();
    let full = build_llm_history(
        std::slice::from_mut(&mut turn),
        id,
        &settings,
        "custom",
        &request,
    );
    assert!(!output(&turn).compacted);
    assert!(full.last().unwrap().content.chars().count() > 900);
    settings.auto_compact = true;
    let reduced = build_llm_history(
        std::slice::from_mut(&mut turn),
        id,
        &settings,
        "custom",
        &request,
    );
    assert_eq!(output(&turn).output, raw);
    assert!(output(&turn).compacted);
    let last = reduced.last().unwrap();
    assert_eq!(last.role, "tool");
    assert!(last.content.contains("start") && last.content.ends_with("end"));
    assert!(last.content.chars().count() < 300);
    assert_eq!(reduced.first().unwrap().content, "inspect node");

    let mut turn = with_output(&raw);
    let id = turn.id;
    settings.preserve_outputs = false;
    build_llm_history(
        std::slice::from_mut(&mut turn),
        id,
        &settings,
        "custom",
        &request,
    );
    assert_eq!(output(&turn).output.chars().count(), 180);
}

#[test]
fn current_prompt_is_not_duplicated_and_previous_turns_are_trimmed_as_groups() {
    let current = question("latest");
    let id = current.id;
    let mut turns = [
        question("oldest"),
        question("previous"),
        current,
        question("future"),
    ];
    turns[1].final_answer = Some("answer".repeat(1_000));
    let request = ChatRequest {
        prompt: "latest".into(),
        ..Default::default()
    };
    let mut settings = AiContextSettings {
        history_turns: Some(1),
        ..Default::default()
    };
    let messages = build_llm_history(&mut turns, id, &settings, "model", &request);
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0].content, "previous");
    assert_eq!(messages[1].role, "assistant");
    assert!(!turns[1].compacted);
    settings.window_tokens = Some(1_024);
    let request = ChatRequest {
        context: "terminal".repeat(300),
        ..request
    };
    let messages = build_llm_history(&mut turns, id, &settings, "model", &request);
    assert!(turns[1].compacted);
    assert!(messages.is_empty());
    assert_eq!(turns[1].final_answer.as_ref().unwrap().len(), 6_000);
    assert!(!turns[0].compacted && !turns[2].compacted && !turns[3].compacted);
}

#[test]
fn explicit_budget_bounds_multibyte_messages_without_truncating_the_timeline() {
    let mut turn = with_output(&"甲乙".repeat(10_000));
    let id = turn.id;
    let settings = AiContextSettings {
        tool_budget_chars: Some(1_000),
        ..Default::default()
    };
    let history = build_llm_history(
        std::slice::from_mut(&mut turn),
        id,
        &settings,
        "deepseek-pro",
        &Default::default(),
    );
    assert_eq!(history.len(), 2);
    assert!(history[1].content.chars().count() <= 1_000);
    assert!(history[1].content.contains("甲乙"));
    assert_eq!(output(&turn).output.chars().count(), 20_000);
    assert!(!output(&turn).compacted);
}

#[test]
fn draft_ring_previews_compaction_and_trimming_without_touching_prior_turns() {
    let mut turns: Vec<_> = (0..6)
        .map(|_| {
            let mut t = with_output(&"日志".repeat(2_000));
            t.final_answer = Some("x".repeat(2_000));
            t
        })
        .collect();
    let mut settings = AiContextSettings {
        window_tokens: Some(1_024),
        history_turns: Some(6),
        preserve_outputs: false,
        ..Default::default()
    };
    let budget = Budget::new("custom", &settings);
    let request = ChatRequest {
        prompt: "next".into(),
        ..Default::default()
    };
    let base = Costs::for_request(&request);
    let preview = ContextUsage::estimate(&turns, None, budget, &settings, base);
    assert!(preview.costs.total() <= budget.threshold(&settings));
    assert!(preview.costs.tools > 0);
    assert!(turns.iter().all(|t| !t.compacted && !output(t).compacted));
    assert_eq!(output(&turns[0]).output.chars().count(), 4_000);
    settings.auto_compact = false;
    let normal = ContextUsage::estimate(&turns, None, budget, &settings, base);
    assert!(normal.costs.total() > budget.window);
    settings.auto_compact = true;
    let current = question(&request.prompt);
    let id = current.id;
    turns.push(current);
    let sent = build_llm_history(&mut turns, id, &settings, "custom", &request);
    assert_eq!(preview.costs.total(), base.with_history(&sent).total());
    assert!(turns[0].compacted);
    assert_eq!(output(&turns[0]).output.chars().count(), 180);
}

#[test]
fn above_threshold_draft_does_not_drop_the_draft_or_need_an_active_turn() {
    let settings = AiContextSettings {
        window_tokens: Some(1_024),
        ..Default::default()
    };
    let budget = Budget::new("custom", &settings);
    let base = Costs {
        chat: 1_500,
        ..Default::default()
    };
    for turns in [vec![], vec![question("old")]] {
        let preview = ContextUsage::estimate(&turns, None, budget, &settings, base);
        assert_eq!(preview.costs.total(), base.total());
    }
}

#[test]
fn manual_compaction_only_affects_selected_history_and_finished_active_tools() {
    let raw = "x".repeat(3_000);
    let mut turns = [
        with_output(&raw),
        with_output(&raw),
        with_output(&raw),
        with_output(&raw),
    ];
    turns[2].user_prompt = "y".repeat(1_000);
    let id = turns[2].id;
    let settings = AiContextSettings {
        history_turns: Some(1),
        ..Default::default()
    };
    let budget = Budget::new("custom", &settings);
    let freed = compact_turns_outputs(&mut turns, Some(id), budget, false);
    assert!(freed > 0);
    assert_eq!(output(&turns[0]).output, raw);
    assert_eq!(output(&turns[3]).output, raw);
    assert!(turns[1].compacted);
    assert_eq!(output(&turns[1]).output.chars().count(), 180);
    assert_eq!(output(&turns[2]).output.chars().count(), 180);
    assert!(!turns[2].compacted);
    assert_eq!(turns[2].user_prompt.len(), 1_000);
    let after = ContextUsage::estimate(&turns, Some(id), budget, &settings, Costs::default());
    assert!(!after.can_compact);
    assert_eq!(
        compact_turns_outputs(&mut turns, Some(id), budget, false),
        0
    );
}

#[gpui_kit::test]
fn popover_opens_with_live_controls_and_a_settings_shortcut(cx: &mut gpui_kit::TestAppContext) {
    use gpui_kit::{AppContext, WeakEntity, base::Root, test::TestWindowExt};
    cx.update(|app| {
        gpui_kit::init(app);
        app.set_global(AiProviders::default());
        app.set_reduce_motion(true);
    });
    let (_, cx) = cx.add_window_view(|window, app| {
        let panel = app.new(|cx| {
            let mut panel = AiPanel::new(WeakEntity::new_invalid(), window, cx);
            panel.copilot.turns.push(with_output(&"日志".repeat(500)));
            panel
        });
        Root::new(panel, window, app)
    });
    cx.run_until_parked();
    cx.update(|window, app| {
        window.render_frame(app);
        window.click("ai-context-ring", app);
    });
    cx.run_until_parked();
    cx.update(|window, app| {
        window.render_frame(app);
        assert!(window.find("ai-compact").visible());
        assert!(window.find("ai-context-settings").visible());
        assert!(window.find("ai-ctx-term").visible());
    });
}
