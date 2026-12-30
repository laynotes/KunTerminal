//! Link a tab's focused SSH pane to the file manager in this window.
use super::*;
use crate::i18n::tr;
use crate::terminal_view::directory_command;

pub(super) fn same_server(session: &SessionInfo, profile: &Connection) -> bool {
    let host = profile
        .host
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']');
    session.connection_id == profile.id
        && session.host.eq_ignore_ascii_case(host)
        && session.username == profile.username.trim()
        && (session.ssh_port == 0 || i32::from(session.ssh_port) == profile.port)
}

impl TerminalWorkspace {
    pub(super) fn tab_file_actions(&self, id: &str, cx: &App) -> Option<(bool, bool)> {
        let tab = self.tabs.iter().find(|tab| tab.id == id)?;
        let view = self.panes.get(&tab.focused_pane_id)?.read(cx);
        view.connection_id.as_deref()?;
        let active = view.status == TerminalSessionStatus::Active;
        Some((
            active && view.reported_directory().is_some(),
            active && view.shell_os != "windows",
        ))
    }

    pub(super) fn open_tab_files(
        &self,
        index: usize,
        use_cwd: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pane_id = &self.tabs[index].focused_pane_id;
        let Some(pane) = self.panes.get(pane_id) else {
            return;
        };
        let view = pane.read(cx);
        let Some(profile) = view.connection_id.clone() else {
            return;
        };
        let path = if use_cwd {
            let Some(path) = view.reported_directory() else {
                return;
            };
            Some(path.clone())
        } else {
            None
        };
        let session = self.recovery.session(pane_id).cloned();
        let app = self.app.clone();
        // Leave the workspace update before switching the app page.
        window.defer(cx, move |window, cx| {
            let _ = app.update(cx, |app, cx| {
                let Some(conn) = app.saved_ssh_connection(&profile).filter(|conn| {
                    session
                        .as_ref()
                        .is_none_or(|session| same_server(session, conn))
                }) else {
                    window.push_notification(
                        warning_notification(
                            tr("SSH 连接配置已移除或目标已更改，请重新连接。"),
                            cx,
                        ),
                        cx,
                    );
                    return;
                };
                app.open_terminal_files(conn, path, window, cx);
            });
        });
    }

    pub(crate) fn open_ssh_directory(
        &mut self,
        conn: Connection,
        path: String,
        jump_notice: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(command) = directory_command(&path) else {
            return;
        };
        // Prefer the active pane, then a matching pane in the other tabs.
        // Never type into a busy shell or rely on a prompt-like string to
        // commandeer an existing terminal.
        let active = self.active_pane_id();
        let existing = self
            .tabs
            .iter()
            .flat_map(|tab| {
                tab.layout
                    .pane_ids()
                    .into_iter()
                    .map(move |id| (tab.id.clone(), id))
            })
            .filter(|(_, id)| {
                let Some(view) = self.panes.get(id).map(|pane| pane.read(cx)) else {
                    return false;
                };
                view.can_reuse_for_directory()
                    && self.recovery.session(id).is_some_and(|session| {
                        session.id == view.session_id
                            && session.ssh_port != 0
                            && same_server(session, &conn)
                    })
            })
            .max_by_key(|(_, id)| Some(id.as_str()) == active);
        if let Some((tab_id, pane_id)) = existing
            && let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == tab_id)
            && let Some(pane) = self.panes.get(&pane_id)
        {
            pane.update(cx, |view, cx| view.run_command_snippet(&command, cx));
            tab.focused_pane_id = pane_id;
            self.select_tab(Some(tab_id), cx);
            self.focus_active_terminal(window, cx);
            cx.notify();
            return;
        }
        let (pane_id, pane) = self.spawn_connecting_ssh(conn, jump_notice, cx);
        pane.update(cx, |view, _| view.pending_directory = Some(path));
        let title = pane.read(cx).title.to_string();
        self.insert_tab(pane_id, pane, title, window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::views::confirm::ConfirmTestExt;
    use gpui_kit::{AppContext, TestAppContext};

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
    fn ssh_tab_menu_offers_session_only_integration_before_sending_anything(
        cx: &mut TestAppContext,
    ) {
        use gpui_kit::{base::Root, test::TestWindowExt};
        cx.update(|app| {
            gpui_kit::init(app);
            app.set_global(ConnectedProfiles::default());
        });
        let (output, events) = async_channel::unbounded();
        let (sink, writes) = async_channel::unbounded();
        let mut close_id = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let workspace = cx.new(|cx| {
                let mut ws = TerminalWorkspace::new(
                    Arc::new(kun_core::InProcessBackend::new()),
                    crate::theme::ThemeMode::Light,
                    14.,
                    Default::default(),
                    WeakEntity::new_invalid(),
                    window,
                    cx,
                );
                let pane = cx.new(|cx| {
                    let mut pane = TerminalView::new(
                        "session".into(),
                        "test".into(),
                        "test",
                        Some("server".into()),
                        Arc::new(Sink(sink)),
                        crate::theme::ThemeSkin::Paper,
                        14.,
                        cx,
                    );
                    pane.start_output(events, false, cx);
                    pane
                });
                ws.insert_tab("test".into(), pane, "test".into(), window, cx);
                close_id = Some(SharedString::from(format!(
                    "term-tab-close-{}",
                    ws.tabs[0].id
                )));
                ws
            });
            Root::new(workspace, window, cx)
        });
        output
            .try_send(PtyEvent::Data(b"user@host $ ".to_vec()))
            .unwrap();
        cx.run_until_parked();
        cx.update(|window, app| {
            window.render_frame(app);
            window.right_click(close_id.unwrap(), app);
        });
        cx.run_until_parked();
        cx.update(|window, app| {
            window.render_frame(app);
            assert_eq!(window.find_all("popup-menu").len(), 1);
            for _ in 0..4 {
                window.press("down", app);
            }
            window.press("enter", app);
        });
        assert!(cx.has_confirm_dialog());
        cx.answer_confirm(false);
        cx.run_until_parked();
        assert!(writes.is_empty());
    }

    #[gpui_kit::test]
    fn open_directory_uses_one_fresh_shell_or_an_idle_integrated_pane(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let cx = cx.add_empty_window();
        let (output, events) = async_channel::unbounded();
        let (sink, writes) = async_channel::unbounded();
        let profile = Connection {
            id: "test".into(),
            host: "local.invalid".into(),
            username: "user".into(),
            port: 22,
            ..Default::default()
        };
        // No view is mounted. Attach fake PTY streams in place of SSH.
        let ws = cx.update(|window, app| {
            app.new(|cx| {
                let mut ws = TerminalWorkspace::new(
                    Arc::new(kun_core::InProcessBackend::new()),
                    crate::theme::ThemeMode::Light,
                    14.,
                    Default::default(),
                    WeakEntity::new_invalid(),
                    window,
                    cx,
                );
                ws.open_ssh_directory(profile.clone(), "/first".into(), None, window, cx);
                let id = ws.active_pane_id().unwrap().to_owned();
                let info = SessionInfo {
                    id: "one".into(),
                    connection_id: profile.id.clone(),
                    host: profile.host.clone(),
                    username: profile.username.clone(),
                    mode: "ssh".into(),
                    ssh_port: 22,
                    ..Default::default()
                };
                assert!(ws.attach_pane(&id, (info, Arc::new(Sink(sink)), events), Ok(None), cx));
                ws
            })
        });
        assert!(writes.is_empty());
        output
            .try_send(PtyEvent::Data(b"user@host $ ".to_vec()))
            .unwrap();
        cx.run_until_parked();
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(200));
        assert_eq!(writes.try_recv().unwrap(), b"cd -- '/first'");
        assert_eq!(writes.try_recv().unwrap(), b"\r");
        output
            .try_send(PtyEvent::Data(b"\r\n\x1b]7;file://localhost/a%20".to_vec()))
            .unwrap();
        cx.run_until_parked();
        output
            .try_send(PtyEvent::Data(
                b"b\x1b\\\x1b]133;A\x07shell$ \x1b]133;B\x07".to_vec(),
            ))
            .unwrap();
        cx.run_until_parked();
        cx.update(|window, app| {
            ws.update(app, |ws, cx| {
                assert_eq!(ws.tab_file_actions(&ws.tabs[0].id, cx), Some((true, true)));
                let pane = ws.focused_pane_entity().unwrap();
                assert_eq!(pane.read(cx).reported_directory().unwrap(), "/a b");
                ws.open_ssh_directory(profile.clone(), "/second".into(), None, window, cx);
                assert_eq!(ws.tab_count(), 1);
                assert_eq!(writes.try_recv().unwrap(), b"cd -- '/second'");
                assert_eq!(writes.try_recv().unwrap(), b"\r");
                // The pane is now dirty. Do not inject into an in-flight command.
                ws.open_ssh_directory(profile, "/third".into(), None, window, cx);
                assert_eq!(ws.tab_count(), 2);
                assert!(writes.is_empty());
                let pane = ws.focused_pane_entity().unwrap();
                assert_eq!(pane.read(cx).pending_directory.as_deref(), Some("/third"));
                ws.ssh_failed(ws.active_pane_id().unwrap(), "failed", cx);
                assert!(pane.read(cx).pending_directory.is_none());
            })
        });
    }

    #[test]
    fn stale_profiles_cannot_retarget_a_directory() {
        let session = SessionInfo {
            connection_id: "same-id".into(),
            username: "ops".into(),
            host: "::1".into(),
            ssh_port: 2222,
            ..Default::default()
        };
        let profile = Connection {
            id: "same-id".into(),
            username: "ops".into(),
            host: "[::1]".into(),
            port: 2222,
            ..Default::default()
        };
        assert!(same_server(&session, &profile));
        for changed in [
            Connection {
                id: "other".into(),
                ..profile.clone()
            },
            Connection {
                username: "different".into(),
                ..profile.clone()
            },
            Connection {
                host: "other".into(),
                ..profile.clone()
            },
            Connection {
                port: 22,
                ..profile.clone()
            },
        ] {
            assert!(!same_server(&session, &changed));
        }
    }
}
