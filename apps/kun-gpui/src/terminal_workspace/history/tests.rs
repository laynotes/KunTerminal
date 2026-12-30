use super::*;
use crate::views::confirm::ConfirmTestExt;
use gpui_kit::{TestAppContext, WeakEntity, base::Root, test::TestWindowExt};
use kun_terminal::{PtyError, PtyEvent, TerminalTransport};
use std::sync::Arc;

struct Sink(async_channel::Sender<Vec<u8>>);
impl TerminalTransport for Sink {
    fn write(&self, bytes: &[u8]) -> Result<(), PtyError> {
        self.0.try_send(bytes.to_owned()).unwrap();
        Ok(())
    }
    fn resize(&self, _: u16, _: u16) -> Result<(), PtyError> {
        Ok(())
    }
    fn close(&self) {}
}

#[test]
fn failed_filter_never_assumes_unreported_exit_is_success() {
    assert!(ResultFilter::All.matches(None));
    assert!(!ResultFilter::Success.matches(None));
    assert!(!ResultFilter::Failed.matches(None));
    assert!(ResultFilter::Failed.matches(Some(1)));
    assert!(ResultFilter::Unknown.matches(None));
}

fn block(command: &str, host: &str, started: i64) -> Block {
    Block {
        id: Uuid::new_v4(),
        command: command.into(),
        host: host.into(),
        shell: "posix".into(),
        connection: Some(host.into()),
        started,
        elapsed_ms: 1,
        exit: Some(0),
        starred: false,
        session: "s".into(),
        output: None,
    }
}

#[test]
fn frequency_stats_merge_identical_commands_and_sort() {
    let entries = [
        block("ls -l", "a", 10),
        block("pwd", "a", 20),
        block("ls -l", "b", 30),
        block("  ls -l  ", "a", 25),
        block("pwd", "a", 40),
        block("echo hi", "b", 50),
        block("echo later", "b", 70),
        block("   ", "a", 60),
    ];
    let mut cache = FrequencyCache::default();
    let stats = cache.rows(&entries.each_ref(), FrequencySort::Count);
    assert_eq!(stats.len(), 4);
    assert_eq!(entries[stats[0].latest].command, "ls -l");
    assert_eq!(stats[0].count, 3);
    assert_eq!(entries[stats[0].latest].started, 30);
    assert_eq!(entries[stats[0].latest].host, "b");
    assert_eq!(stats[0].host_count, 2);
    assert_eq!(stats[0].shell, Some("posix"));
    assert_eq!(entries[stats[1].latest].command, "pwd");
    assert_eq!(stats[1].count, 2);
    assert_eq!(
        stat_hosts_label(stats[1].host_count, &entries[stats[1].latest]),
        "a"
    );
    // Equal counts fall back to most recently used first.
    assert_eq!(entries[stats[2].latest].command, "echo later");
    assert_eq!(entries[stats[3].latest].command, "echo hi");
    let recent = cache.rows(&entries.each_ref(), FrequencySort::Recent);
    assert_eq!(entries[recent[0].latest].command, "echo later");
    assert_eq!(entries[recent[3].latest].command, "ls -l");
}

#[test]
fn frequency_cache_tracks_insertions_filters_order_and_sort_without_copying_blocks() {
    let mut cache = FrequencyCache::default();
    let entries = [
        block("pwd", "a", 4),
        block("ls", "a", 3),
        block("pwd", "b", 2),
        block("pwd", "a", 1),
    ];
    let all = entries.each_ref();
    let first = cache.rows(&all[1..], FrequencySort::Count);
    assert_eq!((first[0].latest, first[0].count), (1, 2));
    // Repainting or changing only the order reuses the same grouped rows.
    let allocation = first.as_ptr();
    assert_eq!(
        cache.rows(&all[1..], FrequencySort::Count).as_ptr(),
        allocation
    );
    let recent = cache.rows(&all[1..], FrequencySort::Recent);
    assert_eq!(recent.as_ptr(), allocation);
    assert_eq!(recent[0].latest, 0);

    let inserted = cache.rows(&all, FrequencySort::Recent);
    assert_eq!((inserted[0].latest, inserted[0].count), (0, 3));
    let filtered = cache.rows(&[all[0], all[2]], FrequencySort::Count);
    assert_eq!((filtered.len(), filtered[0].host_count), (1, 2));
    // A different filter can have the same number of matches.
    let filtered = cache.rows(&[all[0], all[1]], FrequencySort::Count);
    assert_eq!(filtered.len(), 2);
    assert_eq!(filtered[0].latest, 0);
    let reordered = cache.rows(&[all[1], all[0]], FrequencySort::Count);
    assert_eq!(reordered[0].latest, 1);
    assert!(cache.rows(&[], FrequencySort::Count).is_empty());
}

#[test]
fn frequency_keeps_latest_raw_command_and_distinguishes_escaped_spaces() {
    let entries = [
        block("echo hi", "a", 1),
        block("echo hi  ", "a", 2),
        block("echo hi\\ ", "a", 3),
        block("echo hi\\", "a", 4),
        block("echo hi\necho bye", "a", 5),
        block("echo HI", "a", 6),
    ];
    let mut cache = FrequencyCache::default();
    let stats = cache.rows(&entries.each_ref(), FrequencySort::Count);
    assert_eq!(stats.len(), 5);
    assert_eq!(entries[stats[0].latest].command, "echo hi  ");
    assert_eq!(stats[0].count, 2);
    assert_eq!(entries[stats[4].latest].command, "echo hi\\ ");
    assert_ne!(command_key("echo x^ "), command_key("echo x^"));
    assert_ne!(command_key("echo x` "), command_key("echo x`"));
}

#[test]
fn frequency_counts_connections_and_only_suggests_an_unambiguous_shell() {
    let mut entries = [
        block("pwd", "Local Terminal", 1),
        block("pwd", "本地终端", 2),
        block("pwd", "Demo", 3),
        block("pwd", "Demo", 4),
        block("pwd", "New", 5),
    ];
    entries[0].connection = None;
    entries[1].connection = None;
    entries[2].connection = Some("first".into());
    entries[3].connection = Some("second".into());
    entries[4].connection = Some("first".into());
    let mut cache = FrequencyCache::default();
    let local = cache.rows(&entries.each_ref()[..2], FrequencySort::Count);
    assert_eq!(local[0].host_count, 1);
    assert_eq!(
        stat_hosts_label(local[0].host_count, &entries[local[0].latest]),
        "本地终端"
    );
    for different in ["powershell", "", "invalid"] {
        entries[2].shell = different.into();
        let mut cache = FrequencyCache::default();
        let stats = cache.rows(&entries.each_ref(), FrequencySort::Count);
        assert_eq!(stats[0].host_count, 3);
        assert_eq!(entries[stats[0].latest].host, "New");
        assert_eq!(stats[0].shell, None);
    }
}

#[gpui_kit::test]
fn panel_collects_echoed_commands_and_fills_without_an_enter(cx: &mut TestAppContext) {
    cx.update(|app| {
        gpui_kit::init(app);
        app.set_reduce_motion(true);
    });
    let (input, writes) = async_channel::unbounded();
    let (output, events) = async_channel::unbounded();
    let mut fixture = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let ws = cx.new(|cx| {
            TerminalWorkspace::new(
                Arc::new(kun_core::InProcessBackend::new()),
                crate::theme::ThemeMode::Light,
                14.,
                Default::default(),
                WeakEntity::new_invalid(),
                window,
                cx,
            )
        });
        let pane = cx.new(|cx| {
            let mut view = crate::terminal_view::TerminalView::new(
                "test-session".into(),
                "pane".into(),
                "Demo",
                Some("profile".into()),
                Arc::new(Sink(input)),
                crate::theme::ThemeMode::Light,
                14.,
                cx,
            );
            view.start_output(events, false, cx);
            view
        });
        ws.update(cx, |ws, cx| {
            ws.insert_tab("pane".into(), pane.clone(), "Demo".into(), window, cx)
        });
        fixture = Some((ws.clone(), pane));
        Root::new(ws, window, cx)
    });
    let (ws, pane) = fixture.unwrap();
    cx.update(|window, app| {
        window.render_frame(app);
        window.click("toggle-history-btn", app);
        window.render_frame(app);
        assert!(app.global::<History>().enabled);
        window.click("history-enabled", app);
        assert!(!app.global::<History>().enabled);
        window.render_frame(app);
        window.click("history-enabled", app);
        assert!(app.global::<History>().enabled);
    });
    let feed = |bytes: &[u8]| output.try_send(PtyEvent::Data(bytes.to_owned())).unwrap();
    feed(b"\x1b]133;A\x07user@host $ \x1b]133;B\x07");
    cx.run_until_parked();
    pane.update(cx, |view, cx| {
        assert!(view.integration_at_prompt());
        for unsafe_text in [
            "echo a\necho b",
            "pwd\r",
            "echo x\x1b[201~",
            "echo token=sample",
        ] {
            assert!(!view.insert_history(unsafe_text, cx));
        }
        assert!(writes.is_empty());
        view.write_bytes(b"echo test", cx);
        assert!(!view.integration_at_prompt());
        view.write_bytes(b"\r", cx);
    });
    feed(b"echo test\r\n\x1b]133;C\x07");
    cx.run_until_parked();
    pane.update(cx, |view, cx| {
        assert_eq!(
            view.running_history_command(cx.global::<History>()),
            Some("echo test")
        );
        assert!(!view.insert_history("pwd", cx));
    });
    feed(b"test\r\n\x1b]133;D;0\x07\x1b]133;A\x07user@host $ \x1b]133;B\x07");
    cx.run_until_parked();
    cx.update(|window, app| {
        window.render_frame(app);
        let log = app.global::<History>();
        assert_eq!(log.entries.len(), 1);
        let entry = &log.entries[0];
        assert_eq!(entry.command, "echo test");
        assert_eq!(entry.output.as_deref(), Some("test"));
        assert_eq!(entry.exit, Some(0));
        let key = |kind: &str| SharedString::from(format!("history-{kind}-{}", entry.id));
        let (star, expand, fill) = (key("star"), key("expand"), key("insert"));
        window.click(star, app);
        assert!(app.global::<History>().entries[0].starred);
        window.click(expand, app);
        window.render_frame(app);
        assert!(ws.read(app).history.expanded.is_some());
        window.click(fill, app);
        assert_eq!(writes.try_recv().unwrap(), b"echo test");
        assert_eq!(writes.try_recv().unwrap(), b"\r");
        assert_eq!(writes.try_recv().unwrap(), b"echo test");
        assert!(writes.is_empty());
        window.click("history-frequency", app);
        window.render_frame(app);
        assert_eq!(ws.read(app).history.view, HistoryView::Frequency);
        assert!(window.try_find("history-stat-1-records").is_none());
        assert!(window.try_find("history-frequency-min").is_some());
        window.click("history-frequency-min", app);
        window.render_frame(app);
        window.press("down", app);
        window.press("enter", app);
        window.render_frame(app);
        assert_eq!(app.global::<History>().frequency_min, 1);
        window.click("history-stat-1-records", app);
        window.render_frame(app);
        assert_eq!(ws.read(app).history.view.exact_command(), Some("echo test"));
        assert_eq!(ws.read(app).history.search.read(app).value(), "");
        window.click("history-back", app);
        window.render_frame(app);
        assert_eq!(ws.read(app).history.view, HistoryView::Frequency);
        window.click("history-settings", app);
        window.render_frame(app);
        window.click("history-clear", app);
    });
    assert!(cx.has_confirm_dialog());
    cx.answer_confirm(true);
    cx.run_until_parked();
    cx.update(|_, app| assert!(app.global::<History>().entries.is_empty()));
}

#[gpui_kit::test]
fn frequency_records_keep_search_scope_and_support_multiline_commands(cx: &mut TestAppContext) {
    cx.update(|app| {
        gpui_kit::init(app);
        app.set_reduce_motion(true);
    });
    let mut fixture = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let ws = cx.new(|cx| {
            TerminalWorkspace::new(
                Arc::new(kun_core::InProcessBackend::new()),
                crate::theme::ThemeMode::Light,
                14.,
                Default::default(),
                WeakEntity::new_invalid(),
                window,
                cx,
            )
        });
        ws.update(cx, |ws, cx| {
            ws.set_drawer(Some(super::super::Drawer::History), window, cx);
            ws.history
                .search
                .update(cx, |input, cx| input.set_value("prod", window, cx));
        });
        fixture = Some(ws.clone());
        Root::new(ws, window, cx)
    });
    let ws = fixture.unwrap();
    let multiline = "echo hi\necho bye";
    cx.update(|window, app| {
        let log = app.global_mut::<History>();
        log.enabled = true;
        log.set_frequency_min(1);
        log.entries = vec![
            block(multiline, "prod", 6),
            block("ls", "dev", 5),
            block("LS", "prod", 4),
            block("ls -l", "prod", 3),
            block("ls", "prod", 2),
            block("ls ", "prod", 1),
        ];
        window.render_frame(app);
        window.click("history-frequency", app);
        window.render_frame(app);
        window.click("history-stat-1-records", app);
        window.render_frame(app);
        let state = &ws.read(app).history;
        assert_eq!(state.view.exact_command(), Some("ls"));
        assert_eq!(state.search.read(app).value(), "prod");
        let results = state.matching_entries(app.global::<History>(), "prod", None, 6);
        assert_eq!(results.len(), 2);
        assert!(
            results
                .iter()
                .all(|entry| entry.host == "prod" && entry.command.trim() == "ls")
        );

        window.click("history-back", app);
        window.render_frame(app);
        window.click("history-sort-recent", app);
        window.render_frame(app);
        window.click("history-stat-1-expand", app);
        window.render_frame(app);
        let id = app.global::<History>().entries[0].id;
        assert_eq!(ws.read(app).history.expanded, Some(id));
        window.click("history-stat-1-copy", app);
        assert_eq!(
            app.read_from_clipboard().unwrap().text().unwrap(),
            multiline
        );
        window.click("history-stat-1-records", app);
        window.render_frame(app);
        assert_eq!(ws.read(app).history.view.exact_command(), Some(multiline));
        window.click("history-back", app);
        window.render_frame(app);
        let state = &ws.read(app).history;
        assert_eq!(state.view, HistoryView::Frequency);
        assert_eq!(state.sort, FrequencySort::Recent);
        assert_eq!(state.expanded, Some(id));
        assert_eq!(state.search.read(app).value(), "prod");
    });
}

#[gpui_kit::test]
fn frequency_min_applies_after_filters_before_ranking_and_pagination(cx: &mut TestAppContext) {
    cx.update(|app| {
        gpui_kit::init(app);
        app.set_reduce_motion(true);
    });
    let mut fixture = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let ws = cx.new(|cx| {
            TerminalWorkspace::new(
                Arc::new(kun_core::InProcessBackend::new()),
                crate::theme::ThemeMode::Light,
                14.,
                Default::default(),
                WeakEntity::new_invalid(),
                window,
                cx,
            )
        });
        ws.update(cx, |ws, cx| {
            ws.set_drawer(Some(super::super::Drawer::History), window, cx);
            ws.history
                .search
                .update(cx, |i, cx| i.set_value("prod", window, cx));
        });
        fixture = Some(ws.clone());
        Root::new(ws, window, cx)
    });
    let ws = fixture.unwrap();
    cx.update(|window, app| {
        let log = app.global_mut::<History>();
        assert_eq!(log.frequency_min, 5);
        for (command, count, started) in [("pwd", 4, 30), ("ls", 5, 20), ("date", 6, 10)] {
            log.entries
                .extend((0..count).map(|_| block(command, "prod", started)));
        }
        // The fifth pwd is outside the current search. Singletons must not add pages.
        log.entries.push(block("pwd", "dev", 31));
        log.entries
            .extend((0..35).map(|i| block(&format!("echo {i}"), "prod", 40)));
        window.render_frame(app);
        window.click("history-frequency", app);
        window.render_frame(app);
        assert!(window.try_find("history-stat-2-records").is_some());
        assert!(window.try_find("history-stat-3-records").is_none());
        assert!(window.try_find("history-more").is_none());
        window.click("history-sort-recent", app);
        window.render_frame(app);
        window.click("history-stat-1-records", app);
        assert_eq!(ws.read(app).history.view.exact_command(), Some("ls"));
        window.click("history-back", app);
        app.global_mut::<History>().set_frequency_min(6);
        window.render_frame(app);
        assert!(window.try_find("history-stat-1-records").is_some());
        assert!(window.try_find("history-stat-2-records").is_none());
        app.global_mut::<History>().set_frequency_min(7);
        window.render_frame(app);
        assert!(window.try_find("history-stat-1-records").is_none());
        window.click("history-frequency", app);
        window.render_frame(app);
        assert!(window.try_find("history-more").is_some());
        assert_eq!(app.global::<History>().entries.len(), 51);
    });
}
