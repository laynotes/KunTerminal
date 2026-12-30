use super::*;
use crate::persistence::DesktopRuntime;
use crate::views::confirm::ConfirmTestExt;
use gpui_kit::{TestAppContext, base::Root, test::TestWindowExt};

fn fixture(window: &mut Window, cx: &mut App) -> Entity<TerminalWorkspace> {
    cx.new(|cx| {
        let mut ws = TerminalWorkspace::new(
            Arc::new(kun_core::InProcessBackend::new()),
            crate::theme::ThemeMode::Light,
            14.,
            Default::default(),
            WeakEntity::new_invalid(),
            window,
            cx,
        );
        for id in ["Alpha", "Bravo", "Charlie"] {
            let pane = cx.new(|cx| {
                TerminalView::new(
                    format!("session-{id}"),
                    id.into(),
                    id,
                    None,
                    Arc::new(DetachedTerminal),
                    crate::theme::ThemeMode::Light,
                    14.,
                    cx,
                )
            });
            ws.tabs.push(TerminalTab {
                id: id.into(),
                title: id.into(),
                options: TabOptions::default(),
                layout: pane_layout(id, &format!("session-{id}"), None, id),
                focused_pane_id: id.into(),
            });
            ws.panes.insert(id.into(), pane);
        }
        ws.select_tab(Some("Charlie".into()), cx);
        ws.focus_active_terminal(window, cx);
        ws
    })
}

#[gpui_kit::test]
fn drag_rename_and_switch_from_keyboard_search(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let mut workspace = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let ws = fixture(window, cx);
        workspace = Some(ws.clone());
        Root::new(ws, window, cx)
    });
    let ws = workspace.unwrap();
    cx.update(|window, cx| {
        window.render_frame(cx);
        window.drag_to("term-tab-Charlie", "term-tab-Alpha", cx);
        assert_eq!(ws.read(cx).tabs[0].id, "Charlie");
        assert_eq!(ws.read(cx).active_tab_id.as_deref(), Some("Charlie"));
        window.render_frame(cx);
        window.double_click("term-tab-Alpha", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert!(ws.read(cx).tab_tools.edit.is_some());
        window.input("Builder", cx);
        window.press("enter", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        assert_eq!(ws.read(cx).tabs[1].options.alias, "Builder");
        assert_eq!(ws.read(cx).tabs[1].title, "Alpha");
        window.render_frame(cx);
        window.double_click("term-tab-Alpha", cx);
        window.render_frame(cx);
        window.input("Discard", cx);
        window.press("escape", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        assert!(ws.read(cx).tab_tools.edit.is_none());
        assert_eq!(ws.read(cx).tabs[1].options.alias, "Builder");
        window.render_frame(cx);
        window.click("tab-list-trigger", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        window.input("BRAV", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        assert_eq!(ws.read(cx).tab_tools.search.read(cx).value(), "BRAV");
        window.render_frame(cx);
        window.press("enter", cx);
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        assert_eq!(ws.read(cx).active_tab_id.as_deref(), Some("Bravo"));
    });
}

#[gpui_kit::test]
fn pinned_tabs_survive_group_close_and_reopen_starts_fresh_splits(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    // Without a mounted view there is no first layout, so no local process can start.
    cx.add_empty_window().update(|window, app| {
        let ws = fixture(window, app);
        ws.update(app, |ws, cx| {
            ws.handle_tab_action("Bravo", TabAction::TogglePin, window, cx);
            ws.handle_tab_action("Bravo", TabAction::SetColor(TabColor::Amber), window, cx);
            ws.move_tab("Alpha", "Bravo", cx);
            assert_eq!(ws.tabs[0].id, "Bravo");
            assert!(ws.tabs[0].options.pinned);
            let tab = &mut ws.tabs[2];
            assert!(tab.layout.split_pane(
                "Charlie",
                SplitDirection::Vertical,
                pane_layout("second", "old-session", None, "Second")
            ));
            tab.focused_pane_id = "second".into();
            tab.options.alias = "Work".into();
            ws.handle_tab_action("Alpha", TabAction::CloseAll, window, cx);
            assert_eq!(ws.tabs.len(), 1);
            assert_eq!(ws.tabs[0].options.color, TabColor::Amber);
            let last = ws.tab_tools.closed.last_mut().unwrap();
            assert!(matches!(
                last.layout.pane_mut("second"),
                Some(LayoutNode::Pane {
                    session_id: None,
                    ..
                })
            ));
            ws.reopen_tab(window, cx);
            let reopened = &ws.tabs[1];
            assert_ne!(reopened.id, "Charlie");
            assert_eq!(reopened.options.alias, "Work");
            assert_eq!(ws.active_tab_id.as_ref(), Some(&reopened.id));
            let ids = reopened.layout.pane_ids();
            assert_eq!(ids.len(), 2);
            assert_eq!(reopened.focused_pane_id, ids[1]);
            for id in &ids {
                assert!(id != "Charlie" && id != "second");
                assert!(ws.panes[id].read(cx).session_id.is_empty());
            }
        });
    });
}

#[gpui_kit::test]
fn reopening_ssh_requires_confirmation(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let config = kun_core::ConfigStore::at(dir.path().join("config.json"));
    config
        .save_connection(Connection {
            id: "ssh".into(),
            name: "Server".into(),
            username: "dev".into(),
            host: "test.invalid".into(),
            port: 22,
            ..Default::default()
        })
        .unwrap();
    cx.update(|app| {
        gpui_kit::init(app);
        app.set_global(DesktopRuntime::with_config(config));
    });
    let cx = crate::views::confirm::test_window(cx);
    let ws = cx.update(|window, app| {
        let ws = fixture(window, app);
        ws.update(app, |ws, cx| {
            ws.tabs[2].layout = pane_layout("Charlie", "old-session", Some("ssh"), "Server");
            ws.close_tab("Charlie", window, cx);
            ws.reopen_tab(window, cx);
        });
        ws
    });
    assert!(cx.has_confirm_dialog());
    cx.answer_confirm(false);
    cx.run_until_parked();
    cx.update(|window, app| {
        assert_eq!(ws.read(app).tabs.len(), 2);
        ws.update(app, |ws, cx| ws.reopen_tab(window, cx));
    });
    assert!(cx.has_confirm_dialog());
    cx.answer_confirm(true);
    cx.run_until_parked();
    cx.update(|_, app| {
        let ws = ws.read(app);
        assert_eq!(ws.tabs.len(), 3);
        let view = ws.panes[&ws.tabs[2].focused_pane_id].read(app);
        assert_eq!(view.connection_id.as_deref(), Some("ssh"));
        assert!(view.session_id.is_empty());
    });
}

#[gpui_kit::test]
fn shortcut_on_empty_workspace_rejects_changed_ssh_target(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let config = kun_core::ConfigStore::at(dir.path().join("config.json"));
    let mut conn = config
        .save_connection(Connection {
            id: "ssh".into(),
            name: "Server".into(),
            username: "dev".into(),
            host: "test.invalid".into(),
            port: 22,
            ..Default::default()
        })
        .unwrap();
    cx.update(|app| {
        gpui_kit::init(app);
        app.set_global(DesktopRuntime::with_config(config.clone()));
    });
    let mut workspace = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let ws = fixture(window, cx);
        workspace = Some(ws.clone());
        Root::new(ws, window, cx)
    });
    let ws = workspace.unwrap();
    cx.update(|window, app| {
        ws.update(app, |ws, cx| {
            ws.tabs[2].layout = pane_layout("Charlie", "old-session", Some("ssh"), "Server");
            ws.handle_tab_action("Charlie", TabAction::CloseAll, window, cx);
        });
        window.render_frame(app);
        window.press(
            if cfg!(target_os = "macos") {
                "cmd-shift-t"
            } else {
                "ctrl-shift-t"
            },
            app,
        );
    });
    assert!(cx.has_confirm_dialog());
    conn.host = "changed.invalid".into();
    config.save_connection(conn).unwrap();
    cx.answer_confirm(true);
    cx.run_until_parked();
    cx.update(|_, cx| {
        assert!(ws.read(cx).tabs.is_empty());
        assert!(ws.read(cx).panes.is_empty());
    });
}

#[gpui_kit::test]
fn context_menu_edits_only_the_target_tab(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let mut workspace = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let ws = fixture(window, cx);
        workspace = Some(ws.clone());
        Root::new(ws, window, cx)
    });
    let ws = workspace.unwrap();
    cx.update(|window, app| {
        window.render_frame(app);
        window.right_click("term-tab-Bravo", app);
    });
    cx.run_until_parked();
    cx.update(|window, app| {
        window.render_frame(app);
        for _ in 0..5 {
            window.press("down", app);
        }
        window.press("enter", app);
    });
    cx.run_until_parked();
    cx.update(|window, app| {
        window.render_frame(app);
        assert_eq!(ws.read(app).tab_tools.edit.as_ref().unwrap().0, "Bravo");
        window.input("API", app);
        window.press("enter", app);
    });
    cx.run_until_parked();
    cx.update(|window, app| {
        assert_eq!(ws.read(app).tabs[1].options.alias, "API");
        assert!(ws.read(app).tabs[2].options.alias.is_empty());
        window.render_frame(app);
        window.right_click("term-tab-Bravo", app);
    });
    cx.run_until_parked();
    cx.update(|window, app| {
        window.render_frame(app);
        for _ in 0..4 {
            window.press("down", app);
        }
        window.press("enter", app);
    });
    cx.run_until_parked();
    cx.update(|window, app| {
        let front = &ws.read(app).tabs[0];
        assert_eq!(front.id, "Bravo");
        assert!(front.options.pinned);
        window.render_frame(app);
        window.click("term-tab-close-Bravo", app);
    });
    cx.run_until_parked();
    cx.update(|_, app| {
        assert_eq!(ws.read(app).tabs.len(), 3);
        assert!(!ws.read(app).tabs[0].options.pinned);
    });
}
