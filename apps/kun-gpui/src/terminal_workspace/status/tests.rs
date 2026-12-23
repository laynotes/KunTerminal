use super::*;
use gpui_kit::{TestAppContext, base::Root, size, test::TestWindowExt};
use kun_proto::CommandStep;

#[test]
fn clock_handles_long_lived_sessions_and_missing_times() {
    assert_eq!(elapsed("60", 90063).as_deref(), Some("25:00:03"));
    assert_eq!(elapsed("500", 10).as_deref(), Some("00:00:00"));
    assert!(elapsed("", 5).is_none());
    assert_eq!(short("测试服务器", 4), "测试…器");
}

#[test]
fn menu_only_lists_switch_templates_and_prefers_this_profile() {
    let mut state = CommandState::default();
    state.commands.push(CustomCommand {
        title: "pwd".into(),
        command: "pwd".into(),
        ..Default::default()
    });
    for user in ["capaa", "deploy"] {
        state.commands.push(CustomCommand {
            id: user.into(),
            title: format!("Switch to {user}"),
            steps: vec![
                CommandStep {
                    send: "su - root".into(),
                    ..Default::default()
                },
                CommandStep {
                    wait_for: "Password:".into(),
                    secret: true,
                    send: "fixture-password".into(),
                    ..Default::default()
                },
                CommandStep {
                    wait_for: "#".into(),
                    send: format!("su - {user}"),
                    ..Default::default()
                },
            ],
            ..Default::default()
        });
    }
    state.commands[1].scope = kun_proto::ResourceScope::Group;
    state.commands[1].server_group = "Production".into();
    let mut duplicate = state.commands[1].clone();
    duplicate.id = "other".into();
    state.commands.push(duplicate);
    // Out-of-scope private & other-group commands are excluded for this server.
    let mut foreign = state.commands[2].clone();
    foreign.id = "foreign-private".into();
    foreign.scope = kun_proto::ResourceScope::Private;
    foreign.connection_id = "other-srv".into();
    state.commands.push(foreign);

    let options = switch_options(&state, Some("srv-1"), Some("Production"), Some("deploy"));
    assert_eq!(options.len(), 3);
    assert!(options[1].label.contains("Production"));
    assert_ne!(options[1].label, options[2].label);
    assert_eq!(
        options[2].label,
        switch_options(&state, Some("srv-1"), Some("Production"), Some("other"))[0].label
    );
    assert_eq!(options[0].target, "deploy");
    assert!(
        options
            .iter()
            .all(|o| !o.label.contains("fixture-password") && o.id != "foreign-private")
    );

    let mut clean_state = CommandState::default();
    clean_state.commands.push(CustomCommand {
        id: "r1".into(),
        title: "切换root".into(),
        switch_user: Some(kun_proto::SwitchUserSpec {
            strategy: kun_proto::SwitchStrategy::DirectSu,
            target_user: "root".into(),
            has_password: true,
            ..Default::default()
        }),
        ..Default::default()
    });
    clean_state.commands.push(CustomCommand {
        id: "r2".into(),
        title: "生产提权".into(),
        switch_user: Some(kun_proto::SwitchUserSpec {
            strategy: kun_proto::SwitchStrategy::Sudo,
            target_user: "root".into(),
            has_password: false,
            ..Default::default()
        }),
        ..Default::default()
    });
    let clean = switch_options(&clean_state, None, None, None);
    assert_eq!(clean[0].label, "切换root");
    assert_eq!(clean[1].label, "生产提权  ·  root  ·  sudo");
}

#[gpui_kit::test]
fn live_status_actions_use_the_original_ssh_session(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = kun_core::ConfigStore::at(dir.path().join("config.json"));
    store
        .save_connection(Connection {
            name: "Test server".into(),
            id: "example".into(),
            host: "server.example.invalid".into(),
            username: "clog".into(),
            port: 22,
            protocol: "ssh".into(),
            ..Default::default()
        })
        .unwrap();
    cx.update(|app| {
        app.set_global(crate::app::ai_settings::AiProviders::default());
        app.set_global(DesktopRuntime::with_config(store));
        app.set_global(ConnectedProfiles::default());
        gpui_kit::init(app);
        app.set_reduce_motion(true);
    });
    let mut workspace = None;
    let mut owner = None;
    let (tx, rx) = async_channel::unbounded();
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
            let info = SessionInfo {
                id: "session".into(),
                connection_id: "example".into(),
                host: "server.example.invalid".into(),
                username: "clog".into(),
                mode: "ssh".into(),
                ssh_port: 22,
                started_at: "100".into(),
                ..Default::default()
            };
            ws.recovery.attached("pane", &info);
            let pane = ws.mount_pane(
                "pane".into(),
                info,
                Arc::new(DetachedTerminal),
                Some(rx),
                cx,
            );
            ws.insert_tab("pane".into(), pane, "Demo".into(), window, cx);
            ws
        });
        owner = Some(app);
        workspace = Some(ws.clone());
        Root::new(ws, window, cx)
    });
    let ws = workspace.unwrap();
    cx.simulate_resize(size(px(835.), px(608.)));
    cx.update(|window, cx| {
        window.render_frame(cx);
        window.click("status-host", cx);
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().unwrap(),
            "server.example.invalid"
        );
        assert!(window.find("status-user").label().unwrap().contains("clog"));
        assert!(window.find_all("status-directory").is_empty());
    });
    tx.try_send(PtyEvent::Data(b"\x1b]7;file://localhost/srv/test\x07\x1b]133;A\x07\x1b]777;KunUser;root\x07host# \x1b]133;B\x07".to_vec())).unwrap();
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find("status-user").label(), Some("root"));
        assert_eq!(window.find("status-directory").label(), Some("/srv/test"));
        window.click("status-forwards", cx);
        window.render_frame(cx);
        assert!(ws.read(cx).forwards_visible());
        window.click("status-user", cx);
        window.press("down", cx);
        window.press("enter", cx);
        window.render_frame(cx);
        assert_eq!(ws.read(cx).drawer, Some(Drawer::Commands));
        assert_eq!(window.find_all("input-state").len(), 4);
        assert!(
            window.find("commands-save").bounds().bottom()
                <= window.find("status-user").bounds().top()
        );
        let target = Target {
            pane: "pane".into(),
            session: "session".into(),
        };
        let pane = target.current(ws.read(cx), cx).unwrap();
        ws.update(cx, |ws, cx| {
            let mut old = ws.recovery.session("pane").unwrap().clone();
            old.host = "old.example.invalid".into();
            ws.recovery.attached("pane", &old);
            ws.open_session_forwards(&target, window, cx);
            assert!(!ws.forwards_visible());
        });
        pane.update(cx, |view, _| view.session_id = "replacement".into());
        assert!(target.current(ws.read(cx), cx).is_none());
        ws.update(cx, |ws, cx| ws.open_session_forwards(&target, window, cx));
        assert!(!ws.read(cx).forwards_visible());
        pane.update(cx, |view, _| {
            view.session_id = "session".into();
            view.status = TerminalSessionStatus::Closed;
        });
        assert!(target.current(ws.read(cx), cx).is_none());
    });
}
