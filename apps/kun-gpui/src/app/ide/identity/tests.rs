use super::*;
use crate::app::{MainTab, ai_settings::AiProviders};
use crate::persistence::DesktopRuntime;
use gpui_kit::{TestAppContext, base::Root, px, size, test::TestWindowExt};
use kun_core::ConfigStore;
use kun_proto::{ResourceScope, SwitchStrategy, SwitchUserSpec};
use kun_terminal::PtyError;

fn profile() -> Connection {
    Connection {
        id: "server".into(),
        name: "Fixture".into(),
        host: "server.invalid".into(),
        port: 22,
        username: "login".into(),
        group: "Production".into(),
        ..Default::default()
    }
}

#[test]
fn profile_id_alone_is_not_a_host_binding() {
    let ide = IdeState {
        profile: Some(profile()),
        ..Default::default()
    };
    assert!(ide.matches_host(&profile()));
    for changed in [
        Connection {
            host: "other.invalid".into(),
            ..profile()
        },
        Connection {
            username: "other".into(),
            ..profile()
        },
        Connection {
            id: "other".into(),
            ..profile()
        },
        Connection {
            port: 2022,
            ..profile()
        },
        Connection {
            protocol: "ftp".into(),
            ..profile()
        },
    ] {
        assert!(!ide.matches_host(&changed));
    }
}

#[test]
fn saved_action_rechecks_scope_target_and_strategy_before_using_secrets() {
    let host = profile();
    let mut command = CustomCommand {
        id: "via-root".into(),
        scope: ResourceScope::Group,
        server_group: host.group.clone(),
        switch_user: Some(SwitchUserSpec {
            strategy: SwitchStrategy::ViaRootSu,
            target_user: "operator".into(),
            ..Default::default()
        }),
        ..Default::default()
    };
    let plan = resolve_switch(&command).unwrap();
    let action = SwitchActionInfo {
        id: command.id.clone(),
        name: "Operator".into(),
        target_user: plan.target.clone(),
        strategy_display: plan.display(),
        is_default: true,
    };
    assert_eq!(checked_plan(&host, &action, &command).unwrap(), plan);
    let foreign = Connection {
        group: "Sandbox".into(),
        ..profile()
    };
    assert!(checked_plan(&foreign, &action, &command).is_err());
    command.switch_user.as_mut().unwrap().strategy = SwitchStrategy::DirectSu;
    assert!(checked_plan(&host, &action, &command).is_err());
    command.switch_user.as_mut().unwrap().target_user = "root".into();
    assert!(checked_plan(&host, &action, &command).is_err());
    command.switch_user = None;
    command.command = "whoami".into();
    assert!(checked_plan(&host, &action, &command).is_err());
}

#[gpui_kit::test]
fn discard_confirmation_does_not_cover_edits_made_while_connecting(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    cx.add_empty_window().update(|window, cx| {
        let editor = cx.new(|cx| EditorState::new(window, cx).default_value("unsaved"));
        let mut ide = IdeState::default();
        ide.documents.push(IdeDocument {
            path: RemotePath::from("/note"),
            name: "note".into(),
            kind: IdeDocumentKind::Text,
            editor: Some(editor.clone()),
            saved: "saved".into(),
            saving: false,
            preview: false,
            image: None,
            preview_text: None,
        });
        let confirmed = ide.dirty_files(cx);
        assert_eq!(confirmed.len(), 1);
        assert!(!ide.has_unconfirmed_edits(&confirmed, cx));
        editor.update(cx, |editor, cx| {
            editor.set_value("changed again", window, cx)
        });
        assert!(ide.has_unconfirmed_edits(&confirmed, cx));
        editor.update(cx, |editor, cx| editor.set_value("saved", window, cx));
        assert!(!ide.has_unconfirmed_edits(&confirmed, cx));
    });
}

struct Sink(async_channel::Sender<Vec<u8>>);
impl TerminalTransport for Sink {
    fn write(&self, data: &[u8]) -> Result<(), PtyError> {
        self.0.try_send(data.to_vec()).unwrap();
        Ok(())
    }
    fn resize(&self, _: u16, _: u16) -> Result<(), PtyError> {
        Ok(())
    }
    fn close(&self) {}
}

#[gpui_kit::test]
fn ide_terminal_runs_login_then_syncs_only_at_an_idle_current_session(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ConfigStore::at(dir.path().join("config.json"));
    let host = store.save_connection(profile()).unwrap();
    cx.update(|cx| {
        cx.set_global(DesktopRuntime::with_config(store));
        cx.set_global(AiProviders::default());
        gpui_kit::init(cx);
    });
    let (sender, rx) = async_channel::unbounded();
    let (sink, writes) = async_channel::unbounded();
    let mut fixture = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let app = cx.new(|cx| KunTerminalApp::new(None, None, window, cx));
        app.update(cx, |app, cx| {
            app.current_tab = MainTab::Ide;
            app.ide.root = Some(RemotePath::from("/project's folder"));
            app.ide.user = host.username.clone();
            app.ide.profile = Some(host.clone());
            app.set_ide_terminal(
                SessionInfo {
                    id: "current".into(),
                    mode: "ssh".into(),
                    connection_id: host.id,
                    host: host.host,
                    username: host.username,
                    ssh_port: 22,
                    shell: "bash".into(),
                    os_type: "linux".into(),
                    ..Default::default()
                },
                Arc::new(Sink(sink)),
                rx,
                Ok(Some(CustomCommand {
                    command: "whoami".into(),
                    ..Default::default()
                })),
                window,
                cx,
            );
        });
        fixture = Some(app.clone());
        cx.set_reduce_motion(true);
        Root::new(app, window, cx)
    });
    let app = fixture.unwrap();
    cx.simulate_resize(size(px(1050.), px(700.)));
    sender
        .try_send(PtyEvent::Data(b"login@host $ ".to_vec()))
        .unwrap();
    cx.run_until_parked();
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(200));
    assert_eq!(writes.try_recv().unwrap(), b"whoami");
    assert_eq!(writes.try_recv().unwrap(), b"\r");
    sender
        .try_send(PtyEvent::Data(b"whoami\r\nlogin\r\nlogin@host $ ".to_vec()))
        .unwrap();
    cx.run_until_parked();
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(200));
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            let view = app.ide.terminal.as_ref().unwrap().read(cx);
            assert_eq!(view.connection_id.as_deref(), Some("server"));
            assert!(view.can_sync_ide_directory());
            assert!(view.ready_for_ide_command());
            app.handle_ide_action(IdeAction::SyncDirectory("stale".into()), window, cx);
        });
        assert!(writes.is_empty());
        window.render_frame(cx);
        assert!(window.find("ide-user").visible());
        assert!(window.find("ide-terminal-user").visible());
        window.click("ide-sync-directory", cx);
    });
    assert_eq!(writes.try_recv().unwrap(), b"cd -- '/project'\\''s folder'");
    assert_eq!(writes.try_recv().unwrap(), b"\r");
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            assert!(
                !app.ide
                    .terminal
                    .as_ref()
                    .unwrap()
                    .read(cx)
                    .ready_for_ide_command()
            );
            app.handle_ide_action(IdeAction::SyncDirectory("current".into()), window, cx)
        });
    });
    assert!(
        writes.is_empty(),
        "the terminal has not reached a new prompt"
    );
}

#[gpui_kit::test]
fn terminal_excerpt_opens_the_ide_panel_only_for_the_current_session(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ConfigStore::at(dir.path().join("config.json"));
    let host = store.save_connection(profile()).unwrap();
    cx.update(|cx| {
        cx.set_global(DesktopRuntime::with_config(store));
        cx.set_global(AiProviders::default());
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
    });
    let (_sender, rx) = async_channel::unbounded();
    let (sink, writes) = async_channel::unbounded();
    let mut fixture = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let app = cx.new(|cx| {
            let mut app = KunTerminalApp::new(None, None, window, cx);
            app.current_tab = MainTab::Ide;
            app.ide.user = host.username.clone();
            app.ide.profile = Some(host.clone());
            app.set_ide_terminal(
                SessionInfo {
                    id: "running".into(),
                    mode: "ssh".into(),
                    connection_id: host.id,
                    name: "IDE".into(),
                    shell: "bash".into(),
                    os_type: "linux".into(),
                    ..Default::default()
                },
                Arc::new(Sink(sink)),
                rx,
                Ok(None),
                window,
                cx,
            );
            app
        });
        fixture = Some(app.clone());
        Root::new(app, window, cx)
    });
    let app = fixture.unwrap();
    cx.simulate_resize(size(px(1210.), px(740.)));
    cx.run_until_parked();
    for session in ["previous", "running"] {
        cx.update(|window, cx| {
            window.render_frame(cx);
            let terminal = app.read(cx).ide_terminal().unwrap();
            terminal.update(cx, |_, cx| {
                cx.emit(crate::terminal_view::AskAiSelection {
                    session_id: session.to_owned(),
                    text: "alert message".to_owned(),
                })
            });
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.render_frame(cx);
            let app = app.read(cx);
            assert_eq!(app.current_tab, MainTab::Ide);
            assert_eq!(app.ide.layout.ai_collapsed, session != "running");
            let workspace = app.terminal_workspace.read(cx);
            assert_eq!(workspace.active_drawer(), None);
            if session == "running" {
                assert!(window.find("ai-clear-snippet").visible());
                assert!(
                    workspace
                        .ai_panel
                        .read(cx)
                        .focus
                        .contains_focused(window, cx)
                );
            }
        });
    }
    assert!(writes.is_empty());
}

#[gpui_kit::test]
fn ide_terminal_header_toggles_only_when_connected(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ConfigStore::at(dir.path().join("config.json"));
    let host = store.save_connection(profile()).unwrap();
    cx.update(|cx| {
        cx.set_global(DesktopRuntime::with_config(store));
        cx.set_global(AiProviders::default());
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
    });
    let (_sender, rx) = async_channel::unbounded();
    let (sink, _writes) = async_channel::unbounded();
    let mut fixture = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let app = cx.new(|cx| {
            let mut app = KunTerminalApp::new(None, None, window, cx);
            app.current_tab = MainTab::Ide;
            app
        });
        fixture = Some(app.clone());
        Root::new(app, window, cx)
    });
    let app = fixture.unwrap();
    cx.simulate_resize(size(px(1210.), px(740.)));
    cx.run_until_parked();

    // 1. No connection selected: header is non-interactive.
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert!(window.find("ide-terminal-header").visible());
        assert_eq!(window.find("ide-toggle-terminal").disabled(), Some(true));
        window.click("ide-terminal-header", cx);
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        let ide = &app.read(cx).ide;
        assert!(ide.terminal.is_none());
        assert!(ide.layout.terminal_collapsed);
        assert!(!ide.busy);
        assert!(ide.message.is_none());
    });

    // 2. Stale profile while busy is blocked; once idle, clicking dispatches open.
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.ide.profile = Some(Connection {
                host: "stale.invalid".into(),
                ..host.clone()
            });
            app.ide.busy = true;
            cx.notify();
        });
        window.render_frame(cx);
        window.click("ide-terminal-header", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        assert!(app.read(cx).ide.message.is_none());
        app.update(cx, |app, cx| {
            app.ide.busy = false;
            cx.notify();
        });
        window.render_frame(cx);
        window.click("ide-terminal-header", cx);
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        assert!(app.read(cx).ide.message.is_some());
    });

    // 3. Active terminal toggles cleanly without closing the session or affecting right buttons.
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.ide.profile = Some(host.clone());
            app.ide.user = host.username.clone();
            app.ide.message = None;
            app.set_ide_terminal(
                SessionInfo {
                    id: "running".into(),
                    mode: "ssh".into(),
                    connection_id: host.id,
                    host: host.host,
                    username: host.username,
                    ssh_port: 22,
                    name: "IDE".into(),
                    shell: "bash".into(),
                    os_type: "linux".into(),
                    ..Default::default()
                },
                Arc::new(Sink(sink)),
                rx,
                Ok(None),
                window,
                cx,
            );
        });
        window.render_frame(cx);
        assert!(!app.read(cx).ide.layout.terminal_collapsed);
        assert!(window.find("ide-terminal-divider").visible());

        window.click("ide-terminal-header", cx);
        window.render_frame(cx);
        assert!(app.read(cx).ide.layout.terminal_collapsed);
        assert!(app.read(cx).ide.terminal.is_some());
        assert!(window.try_find("ide-terminal-divider").is_none());

        window.click("ide-terminal-header", cx);
        window.render_frame(cx);
        assert!(!app.read(cx).ide.layout.terminal_collapsed);
        assert!(window.find("ide-terminal-divider").visible());
        assert!(
            app.read(cx)
                .ide
                .terminal
                .as_ref()
                .unwrap()
                .read(cx)
                .focus_handle
                .is_focused(window)
        );

        window.click("ide-toggle-ai", cx);
        window.render_frame(cx);
        assert!(!app.read(cx).ide.layout.ai_collapsed);
        assert!(!app.read(cx).ide.layout.terminal_collapsed);
    });
}
