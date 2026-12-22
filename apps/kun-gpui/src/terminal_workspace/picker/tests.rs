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
    let right = window.viewport_size().width - px(8.);
    let expected_left = button.left().min(right - panel.size.width).max(left);
    assert!(
        (panel.top() - button.bottom() - px(8.)).abs() <= px(1.),
        "{panel:?} below {button:?}"
    );
    assert!(
        (panel.left() - expected_left).abs() <= px(1.),
        "{panel:?} aligned to {button:?}"
    );
    assert!(panel.left() >= left && panel.right() <= right);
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

fn make_profile(
    id: &str,
    protocol: &str,
    pinned: bool,
    favorite: bool,
    last_connected: &str,
) -> Connection {
    Connection {
        id: id.into(),
        name: id.into(),
        username: "test".into(),
        host: format!("{id}.invalid"),
        protocol: protocol.into(),
        marks: kun_proto::ConnectionMarks {
            pinned,
            favorite,
            production: false,
        },
        last_connected: last_connected.into(),
        ..Default::default()
    }
}

fn push_detached_tab(ws: &mut TerminalWorkspace, id: &str, cx: &mut Context<TerminalWorkspace>) {
    let id = id.to_owned();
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

#[test]
fn ordered_profiles_sorts_by_pinned_favorite_then_recent_and_skips_ftp() {
    let profiles = vec![
        make_profile("normal-empty", "ssh", false, false, ""),
        make_profile("normal-dash", "ssh", false, false, "—"),
        make_profile("normal-old", "ssh", false, false, "2026-12-20 09:00"),
        make_profile("normal-new", "ssh", false, false, "2026-12-22 10:30"),
        make_profile("fav-empty", "ssh", false, true, ""),
        make_profile("fav-old", "ssh", false, true, "2026-12-19 08:00"),
        make_profile("fav-new", "ssh", false, true, "2026-12-22 11:00"),
        make_profile("pinned-only", "ssh", true, false, "-"),
        make_profile("pinned-fav", "ssh", true, true, "2026-12-18 07:00"),
        make_profile("ftp-top", "ftp", true, true, "2026-12-22 23:59"),
    ];
    let ids: Vec<&str> = ordered_profiles(&profiles)
        .into_iter()
        .map(|conn| conn.id.as_str())
        .collect();
    assert_eq!(
        ids,
        vec![
            "pinned-fav",
            "pinned-only",
            "fav-new",
            "fav-old",
            "fav-empty",
            "normal-new",
            "normal-old",
            "normal-empty",
            "normal-dash",
        ]
    );
}

#[gpui_kit::test]
fn plus_button_trails_short_tabs_pins_on_overflow_and_renders_sorted_profiles(
    cx: &mut TestAppContext,
) {
    let dir = tempfile::tempdir().unwrap();
    let store = kun_core::ConfigStore::at(dir.path().join("config.json"));
    let seeded = [
        make_profile("normal-never", "ssh", false, false, ""),
        make_profile("normal-recent", "ssh", false, false, "2026-12-22 14:00"),
        make_profile("fav-older", "ssh", false, true, "2026-12-20 08:00"),
        make_profile("fav-recent", "ssh", false, true, "2026-12-22 15:00"),
        make_profile("pinned-fav", "ssh", true, true, "2026-12-18 09:00"),
    ];
    for conn in seeded {
        store.save_connection(conn).unwrap();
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
            for n in 0..2 {
                push_detached_tab(&mut ws, &format!("tab{n}"), cx);
            }
            ws.select_tab(Some("tab1".into()), cx);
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
        let strip = window.find("terminal-tab-strip").bounds();
        let last_tab = window.find("term-tab-tab1").bounds();
        let button = window.find("new-terminal-tab-btn").bounds();
        assert!(
            (button.left() - last_tab.right() - px(4.)).abs() <= px(2.),
            "plus button {button:?} should trail last tab {last_tab:?}"
        );
        assert!(
            strip.right() - button.right() > px(200.),
            "plus button {button:?} should not be pinned to far right of {strip:?}"
        );

        window.click("new-terminal-tab-btn", cx);
        draw(window, cx);
        assert_placement(window);

        let expected = [
            "pinned-fav",
            "fav-recent",
            "fav-older",
            "normal-recent",
            "normal-never",
        ];
        let tops: Vec<_> = expected
            .iter()
            .map(|id| {
                window
                    .find(SharedString::from(format!("terminal-picker-profile-{id}")))
                    .bounds()
                    .top()
            })
            .collect();
        for pair in tops.windows(2) {
            assert!(pair[0] < pair[1], "unexpected row order tops={tops:?}");
        }

        window.press("escape", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        ws.update(cx, |ws, cx| {
            for n in 2..18 {
                push_detached_tab(ws, &format!("tab{n}"), cx);
            }
            ws.select_tab(Some("tab17".into()), cx);
            cx.notify();
        });
        draw(window, cx);
        let strip = window.find("terminal-tab-strip").bounds();
        let tabs = window.find("terminal-tabs").bounds();
        let button = window.find("new-terminal-tab-btn").bounds();
        assert!(
            strip.right() - button.right() <= px(8.),
            "plus button {button:?} should pin to right edge of {strip:?}"
        );
        assert!(
            button.left() >= tabs.right(),
            "plus button {button:?} should sit right of scrolling tabs {tabs:?}"
        );

        window.click("new-terminal-tab-btn", cx);
        draw(window, cx);
        assert_placement(window);
    });
    cx.simulate_resize(size(px(620.), px(400.)));
    cx.update(|window, cx| {
        draw(window, cx);
        assert_placement(window);
    });
}
