use super::*;
use crate::app::ai_settings::AiProviders;
use crate::persistence::DesktopRuntime;
use gpui_kit::{TestAppContext, base::Root, size, test::TestWindowExt};
use kun_core::ConfigStore;

#[test]
fn search_combines_public_fields_and_pinyin_and_preserves_ip_fragments() {
    let server = Server::new(&Connection {
        name: "生产数据库".into(),
        username: "Admin".into(),
        host: "192.0.2.107".into(),
        group: "杭州".into(),
        password: "secret-not-searchable".into(),
        private_key_path: "/tmp/private_key".into(),
        ..Default::default()
    });
    assert_eq!(server.score("scsjk hz admin 192.0.2.107"), Some(0));
    assert_eq!(server.score("shengchanshujuku"), Some(0));
    assert!(server.score("数据库 杭州 admn 2.107").is_some());
    assert_eq!(server.score("192.107"), None);
    assert_eq!(server.score("secret-not-searchable"), None);
    assert_eq!(server.score("private_key"), None);
    assert!(server.score("admin").unwrap() < server.score("adm").unwrap());
    assert!(server.score("adm").unwrap() < server.score("dmi").unwrap());
}

#[test]
fn enter_modifiers_map_to_single_actions() {
    assert_eq!(action(Modifiers::none()), Some(Action::Open));
    assert_eq!(action(Modifiers::shift()), Some(Action::Duplicate));
    assert_eq!(
        action(if cfg!(target_os = "macos") {
            Modifiers::command()
        } else {
            Modifiers::control()
        }),
        Some(Action::Files)
    );
    assert_eq!(action(Modifiers::alt()), None);
}

#[test]
fn palette_orders_all_by_pinned_favorite_recent_and_recent_scope_by_time() {
    let make = |id: &str, pinned: bool, favorite: bool, last_connected: &str| {
        Server::new(&Connection {
            id: id.into(),
            name: id.into(),
            host: format!("{id}.invalid"),
            marks: ConnectionMarks {
                pinned,
                favorite,
                production: false,
            },
            last_connected: last_connected.into(),
            ..Default::default()
        })
    };
    let rows: Rc<[Server]> = Rc::from(vec![
        make("normal-never", false, false, "—"),
        make("normal-new", false, false, "2026-12-22 14:00"),
        make("fav-old", false, true, "2026-12-10 08:00"),
        make("fav-new", false, true, "2026-12-20 09:00"),
        make("pinned-dash", true, false, "-"),
    ]);
    let mut palette = Palette {
        rows: rows.clone(),
        matches: Rc::default(),
        scope: Scope::All,
        selected: 0,
        scroll: UniformListScrollHandle::new(),
        previous: None,
    };
    let ids = |palette: &Palette| {
        palette
            .matches
            .iter()
            .map(|&i| palette.rows[i].id.clone())
            .collect::<Vec<_>>()
    };
    palette.filter("");
    assert_eq!(
        ids(&palette),
        vec![
            "pinned-dash",
            "fav-new",
            "fav-old",
            "normal-new",
            "normal-never"
        ]
    );
    palette.scope = Scope::Recent;
    palette.filter("");
    assert_eq!(ids(&palette), vec!["normal-new", "fav-new", "fav-old"]);
}

#[gpui_kit::test]
fn quick_open_filters_scrolls_restores_focus_and_reuses_sessions(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ConfigStore::at(dir.path().join("config.json"));
    cx.update(|cx| {
        cx.set_global(DesktopRuntime::with_config(store));
        cx.set_global(AiProviders::default());
        gpui_kit::init(cx);
    });
    let mut holder = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| {
            let mut app = KunTerminalApp::new(None, None, window, cx);
            app.current_tab = MainTab::Connections;
            // Blank usernames fail validation locally. Seed the workspace
            // before its startup callback so that it never spawns a shell.
            let prod = Connection {
                id: "prod".into(),
                name: "生产数据库".into(),
                host: "db.invalid".into(),
                last_connected: "-".into(),
                marks: ConnectionMarks {
                    favorite: true,
                    production: true,
                    pinned: true,
                },
                ..Default::default()
            };
            app.terminal_workspace.update(cx, |ws, cx| {
                ws.open_connecting_ssh(prod.clone(), None, window, cx);
            });
            app.config_info.state.connections = vec![
                Connection {
                    id: "ftp".into(),
                    protocol: "ftp".into(),
                    ..Default::default()
                },
                Connection {
                    id: "dev".into(),
                    name: "Development".into(),
                    host: "dev.invalid".into(),
                    last_connected: "2026-01-01 12:00".into(),
                    ..Default::default()
                },
                prod,
            ];
            app.config_info
                .state
                .connections
                .extend((0..12).map(|n| Connection {
                    id: format!("node-{n}"),
                    name: format!("Node {n}"),
                    host: format!("node-{n}.invalid"),
                    ..Default::default()
                }));
            app
        });
        cx.set_reduce_motion(true);
        holder = Some(view.clone());
        Root::new(view, window, cx)
    });
    let app = holder.unwrap();
    let open = if cfg!(target_os = "macos") {
        "cmd-p"
    } else {
        "ctrl-p"
    };
    cx.simulate_resize(size(px(860.), px(434.)));
    let previous = cx.update(|window, cx| {
        window.render_frame(cx);
        let previous = app.read(cx).connection_ui.search.read(cx).focus_handle(cx);
        window.focus(&previous, cx);
        window.press(open, cx);
        window.render_frame(cx);
        let palette = app.read(cx).quick_open.palette.as_ref().unwrap();
        assert_eq!(palette.matches.len(), 14);
        assert_eq!(palette.choice(0), Some("prod"));
        assert_eq!(window.find_all("quick-server-prod").len(), 1);
        assert_eq!(window.find_all("quick-prod-prod").len(), 1);
        window.press("up", cx);
        window.render_frame(cx);
        let palette = app.read(cx).quick_open.palette.as_ref().unwrap();
        assert_eq!(palette.choice(palette.selected), Some("node-11"));
        assert_eq!(window.find_all("quick-server-node-11").len(), 1);
        window.press("down", cx);
        window.render_frame(cx);
        window.input("SCSJK", cx);
        previous
    });
    cx.update(|window, cx| {
        window.render_frame(cx);
        let palette = app.read(cx).quick_open.palette.as_ref().unwrap();
        assert_eq!(palette.matches.len(), 1);
        assert_eq!(palette.choice(0), Some("prod"));
        window.input("no-match", cx);
    });
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert!(
            app.read(cx)
                .quick_open
                .palette
                .as_ref()
                .unwrap()
                .matches
                .is_empty()
        );
        window.press("enter", cx);
        assert!(app.read(cx).quick_open.visible());
        assert_eq!(app.read(cx).current_tab, MainTab::Connections);
        window.press("escape", cx);
        window.render_frame(cx);
        assert!(!app.read(cx).quick_open.visible());
        assert!(previous.is_focused(window));
        window.click("quick-open-trigger", cx);
        window.render_frame(cx);
        window.click("quick-recent", cx);
        window.render_frame(cx);
        let palette = app.read(cx).quick_open.palette.as_ref().unwrap();
        assert_eq!(palette.matches.len(), 1);
        assert_eq!(palette.choice(0), Some("dev"));
        window.click("quick-starred", cx);
        window.render_frame(cx);
        let palette = app.read(cx).quick_open.palette.as_ref().unwrap();
        assert_eq!(palette.matches.len(), 1);
        assert_eq!(palette.choice(0), Some("prod"));
        window.press("enter", cx);
        assert_eq!(app.read(cx).current_tab, MainTab::Terminal);
        assert_eq!(app.read(cx).terminal_workspace.read(cx).tab_count(), 1);
        window.press(open, cx);
        window.press("shift-enter", cx);
        assert_eq!(app.read(cx).terminal_workspace.read(cx).tab_count(), 2);
        assert!(!app.read(cx).quick_open.visible());
    });
}
