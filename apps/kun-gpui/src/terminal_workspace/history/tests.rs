use super::*;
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
    let entries = vec![
        block("ls -l", "a", 10),
        block("pwd", "a", 20),
        block("ls -l", "b", 30),
        block("  ls -l  ", "a", 25),
        block("pwd", "a", 40),
        block("echo hi", "b", 50),
        block("echo later", "b", 70),
        block("   ", "a", 60),
    ];
    let stats = aggregate_history(entries.iter());
    assert_eq!(stats.len(), 4);
    assert_eq!(stats[0].command, "ls -l");
    assert_eq!(stats[0].count, 3);
    assert_eq!(stats[0].last_started, 30);
    assert_eq!(stats[0].hosts, vec!["a", "b"]);
    assert_eq!(stats[1].command, "pwd");
    assert_eq!(stats[1].count, 2);
    assert_eq!(stats[1].last_started, 40);
    assert_eq!(stats[1].hosts, vec!["a"]);
    // Equal counts fall back to most recently used first.
    assert_eq!(stats[2].command, "echo later");
    assert_eq!(stats[3].command, "echo hi");
    assert_eq!(stats[2].hosts, vec!["b"]);
    assert_eq!(stat_hosts_label(&stats[0], false), "2 台主机");
    assert_eq!(stat_hosts_label(&stats[0], true), "a");
    assert_eq!(stat_hosts_label(&stats[1], true), "a");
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
        assert!(!app.global::<History>().enabled);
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
        window.click("history-stat-1-records", app);
        window.render_frame(app);
        assert_eq!(ws.read(app).history.view, HistoryView::Detail);
        assert_eq!(ws.read(app).history.search.read(app).value(), "echo test");
        window.click("history-settings", app);
        window.render_frame(app);
        window.click("history-clear", app);
    });
    assert!(cx.has_pending_prompt());
    cx.simulate_prompt_answer(t("清空", "Clear"));
    cx.run_until_parked();
    cx.update(|_, app| assert!(app.global::<History>().entries.is_empty()));
}
