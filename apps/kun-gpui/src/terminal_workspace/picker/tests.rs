use super::*;
use crate::app::ai_settings::AiProviders;
use crate::persistence::DesktopRuntime;
use crate::terminal_workspace::{
    DetachedTerminal, Drawer, TabOptions, TerminalTab, TerminalView, pane_layout,
};
use gpui_kit::{App, ScrollDelta, TestAppContext, base::Root, test::TestWindowExt};
use std::sync::Arc;

fn assert_placement(window: &Window) {
    let button = window.find("new-terminal-tab-btn").bounds();
    let panel = window.find("terminal-picker-panel").bounds();
    let left = px(SIDEBAR_WIDTH + 8.);
    assert!(
        (panel.top() - button.bottom() - px(8.)).abs() <= px(1.),
        "{panel:?} below {button:?}"
    );
    assert!(
        (panel.right() - button.right().max(left + panel.size.width)).abs() <= px(1.),
        "{panel:?} aligned to {button:?}"
    );
    assert!(panel.left() >= left && panel.right() <= window.viewport_size().width - px(8.));
    assert!(panel.bottom() <= window.viewport_size().height - px(8.));
    assert!(panel.left() <= button.center().x && button.center().x <= panel.right());
}

fn draw(window: &mut Window, app: &mut App) {
    window.render_frame(app);
    window.simulate_next_frame(app);
    window.render_frame(app);
}

#[gpui_kit::test]
fn picker_follows_plus_across_resize_search_and_overflowing_tabs(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = kun_core::ConfigStore::at(dir.path().join("config.json"));
    for n in 0..24 {
        store
            .save_connection(kun_proto::Connection {
                id: format!("profile{n}"),
                name: format!("Server{n}"),
                username: "test".into(),
                host: format!("host{n}.invalid"),
                ..Default::default()
            })
            .unwrap();
    }
    cx.update(|cx| {
        cx.set_global(DesktopRuntime::with_config(store));
        cx.set_global(AiProviders::default());
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut owner = None;
    let mut workspace = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let app = cx.new(|cx| KunTerminalApp::new(None, None, window, cx));
        let ws = cx.new(|cx| {
            let mut ws = TerminalWorkspace::new(
                Arc::new(kun_core::InProcessBackend::new()),
                crate::theme::ThemeMode::Light,
                14.,
                Default::default(),
                app.downgrade(),
                window,
                cx,
            );
            // Detached panes model the tab strip without starting a shell.
            for n in 0..18 {
                let id = format!("tab{n}");
                let pane = cx.new(|cx| {
                    TerminalView::new(
                        id.clone(),
                        id.clone(),
                        id.clone(),
                        None,
                        Arc::new(DetachedTerminal),
                        crate::theme::ThemeMode::Light,
                        14.,
                        cx,
                    )
                });
                ws.tabs.push(TerminalTab {
                    id: id.clone(),
                    title: id.clone(),
                    options: TabOptions::default(),
                    layout: pane_layout(&id, &id, None, &id),
                    focused_pane_id: id.clone(),
                });
                ws.panes.insert(id, pane);
            }
            ws.select_tab(Some("tab17".into()), cx);
            ws.drawer = Some(Drawer::Commands);
            ws.focus_active_terminal(window, cx);
            ws
        });
        owner = Some(app);
        workspace = Some(ws.clone());
        Root::new(ws, window, cx)
    });
    let ws = workspace.unwrap();
    cx.simulate_resize(size(px(1450.), px(850.)));
    cx.update(|window, cx| {
        draw(window, cx);
        window.click("new-terminal-tab-btn", cx);
        draw(window, cx);
        assert_placement(window);
        assert!(
            ws.read(cx)
                .picker
                .search
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
        );
    });
    cx.simulate_resize(size(px(620.), px(400.)));
    cx.update(|window, cx| {
        draw(window, cx);
        assert_placement(window);
        let before = window.find("terminal-picker-profile-profile0").bounds();
        window.scroll(
            "terminal-picker-profile-profile0",
            ScrollDelta::Lines(point(0., -4.)),
            cx,
        );
        draw(window, cx);
        assert!(
            window
                .find("terminal-picker-profile-profile0")
                .bounds()
                .top()
                < before.top()
        );
        window.input("Server23", cx);
        draw(window, cx);
        assert_placement(window);
        assert!(
            window
                .try_find("terminal-picker-profile-profile0")
                .is_none()
        );
        assert!(
            window.find("terminal-picker-options").bounds().contains(
                &window
                    .find("terminal-picker-profile-profile23")
                    .bounds()
                    .center()
            )
        );
        window.press("escape", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        draw(window, cx);
        assert!(window.try_find("terminal-picker-panel").is_none());
        assert!(ws.read(cx).picker.search.read(cx).value().is_empty());
        assert_eq!(ws.read(cx).active_tab_id.as_deref(), Some("tab17"));
    });
}
