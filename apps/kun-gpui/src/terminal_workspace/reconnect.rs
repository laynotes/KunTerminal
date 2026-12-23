//! Each pane owns at most one countdown or connection attempt. Its ticket
//! lets the SSH completion path discard late results after cancel or close.
use std::collections::HashMap;
use std::time::Duration;

use gpui_kit::{AnyElement, App, Context, EventEmitter, SharedString, Task, div, prelude::*, px};
use kun_core::CoreError;
use kun_proto::{Connection, ReconnectSettings, SessionInfo};
use kun_terminal::exit;
use uuid::Uuid;

use super::{KunTheme, TerminalSessionStatus, TerminalWorkspace};
use crate::diagnostics::{Kind, record};
use crate::i18n::{english, tr};
use crate::persistence::DesktopRuntime;
use crate::views::controls::micro_button;

#[derive(Default)]
pub(super) struct Recovery {
    targets: HashMap<String, SessionInfo>,
    pending: HashMap<String, Retry>,
}

struct Retry {
    token: Uuid,
    attempt: u32,
    limit: u32,
    countdown: u32,
    timer: Option<Task<()>>,
}

pub(crate) struct RetryDue {
    pub pane: String,
    token: Uuid,
}

impl EventEmitter<RetryDue> for TerminalWorkspace {}

impl Recovery {
    pub(super) fn session(&self, pane: &str) -> Option<&SessionInfo> {
        self.targets.get(pane)
    }

    pub(super) fn attached(&mut self, pane: &str, session: &SessionInfo) {
        self.remove(pane);
        if !session.id.is_empty() {
            self.targets.insert(pane.to_owned(), session.clone());
        }
    }

    pub(super) fn remove(&mut self, pane: &str) {
        self.targets.remove(pane);
        self.pending.remove(pane);
    }

    pub(super) fn take(&mut self, pane: &str) -> Option<SessionInfo> {
        self.pending.remove(pane);
        self.targets.remove(pane)
    }

    fn profile(&self, pane: &str, cx: &App) -> Option<(Connection, ReconnectSettings)> {
        let session = self.targets.get(pane).filter(|s| s.mode == "ssh")?;
        let runtime = cx.try_global::<DesktopRuntime>()?;
        if runtime.quitting {
            return None;
        }
        let state = runtime.config.load_readonly().state;
        let policy = state.settings.ssh_reconnect;
        let conn = state
            .connections
            .into_iter()
            .find(|c| c.id == session.connection_id)?;
        // Never retry an edited endpoint or an old daemon attachment
        // whose original port cannot be verified.
        (conn.auto_reconnect.unwrap_or(policy.enabled)
            && kun_core::is_ssh_capable(&conn)
            && session.ssh_port != 0
            && super::files::same_server(session, &conn))
        .then_some((conn, policy))
    }
}

fn lost(reason: &str) -> bool {
    matches!(reason, exit::NETWORK_LOST | exit::KEEPALIVE_TIMEOUT)
}

fn transient(error: &CoreError) -> bool {
    // The v1 daemon wraps non-fingerprint errors in Internal. Be conservative:
    // only retry known dial failures, never permissions, credentials or keys.
    let (CoreError::Ssh(msg) | CoreError::Internal(msg)) = error else {
        return false;
    };
    !msg.starts_with("authentication failed:")
        && [
            "SSH 握手失败",
            "连接超时 (",
            "启动远程终端超时",
            "打开 SSH 会话通道失败",
            "Connection refused",
            "Connection reset",
            "Network is unreachable",
            "No route to host",
            "Connection timed out",
            "连接目标主机失败",
        ]
        .iter()
        .any(|part| msg.contains(part))
}

impl TerminalWorkspace {
    pub(crate) fn start_manual_reconnect(
        &mut self,
        pane: &str,
        connection: &str,
        notice: Option<&str>,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.start_reconnect(pane, connection, notice, cx) {
            return false;
        }
        self.recovery.pending.remove(pane);
        true
    }

    pub(super) fn on_session_exit(&mut self, id: &str, session: &str, cx: &mut Context<Self>) {
        let Some(pane) = self.panes.get(id) else {
            return;
        };
        let view = pane.read(cx);
        if view.session_id != session
            || view.status != TerminalSessionStatus::Closed
            || !self
                .recovery
                .targets
                .get(id)
                .is_some_and(|s| s.mode == "ssh" && s.id == session)
        {
            return;
        }
        let reason = view.exit_reason.as_deref().unwrap_or_default();
        if lost(reason) {
            record(if reason == exit::NETWORK_LOST {
                Kind::NetworkLost
            } else {
                Kind::HeartbeatTimeout
            });
            self.schedule_retry(id, 1, cx);
        }
    }

    fn schedule_retry(&mut self, id: &str, attempt: u32, cx: &mut Context<Self>) {
        let Some((_, policy)) = self.recovery.profile(id, cx) else {
            return;
        };
        let Some(countdown) = policy.delay(attempt) else {
            if let Some(pane) = self.panes.get(id) {
                pane.update(cx, |view, cx| {
                    view.notice(tr("自动重连次数已用完，可按 Enter 手动重连"), cx)
                });
            }
            return;
        };
        let token = Uuid::new_v4();
        let pane = id.to_owned();
        let timer = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let tick = this.update(cx, |ws, cx| {
                    let Some(retry) = ws
                        .recovery
                        .pending
                        .get_mut(&pane)
                        .filter(|r| r.token == token)
                    else {
                        return false;
                    };
                    retry.countdown = retry.countdown.saturating_sub(1);
                    let done = retry.countdown == 0;
                    if done {
                        cx.emit(RetryDue {
                            pane: pane.clone(),
                            token,
                        });
                    }
                    cx.notify();
                    !done
                });
                if !matches!(tick, Ok(true)) {
                    break;
                }
            }
        });
        self.recovery.pending.insert(
            id.to_owned(),
            Retry {
                token,
                attempt,
                limit: policy.attempts,
                countdown,
                timer: Some(timer),
            },
        );
        cx.notify();
    }

    pub(crate) fn begin_retry(
        &mut self,
        due: &RetryDue,
        cx: &mut Context<Self>,
    ) -> Option<Connection> {
        let id = &due.pane;
        let retry = self.recovery.pending.get_mut(id)?;
        if retry.token != due.token || retry.timer.take().is_none() {
            return None;
        }
        retry.countdown = 0;
        let attempt = retry.attempt;
        if let Some((conn, policy)) = self.recovery.profile(id, cx)
            && policy.delay(attempt).is_some()
            && self.start_reconnect(id, &conn.id, None, cx)
        {
            record(Kind::Retry);
            return Some(conn);
        }
        self.cancel_retry(id, cx);
        None
    }

    pub(crate) fn retry_token(&self, id: &str) -> Option<Uuid> {
        self.recovery
            .pending
            .get(id)
            .filter(|r| r.timer.is_none())
            .map(|r| r.token)
    }

    pub(crate) fn retry_failed(&mut self, id: &str, error: &CoreError, cx: &mut Context<Self>) {
        let Some(retry) = self.recovery.pending.remove(id) else {
            return;
        };
        let msg = if matches!(error, CoreError::HostKeyConflict(_)) {
            tr("主机指纹需要确认，已停止自动重连").to_owned()
        } else {
            crate::i18n::error(error)
        };
        self.ssh_failed(id, &msg, cx);
        if transient(error) {
            self.schedule_retry(id, retry.attempt + 1, cx);
        }
    }

    pub(crate) fn cancel_retry(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        if self.recovery.pending.remove(id).is_none() {
            return false;
        }
        record(Kind::RetryCancelled);
        self.ssh_failed(id, tr("已取消自动重连"), cx);
        true
    }

    pub(crate) fn recheck_retries(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<_> = self
            .recovery
            .pending
            .iter()
            .filter(|(id, r)| {
                self.recovery
                    .profile(id, cx)
                    .is_none_or(|(_, policy)| policy.delay(r.attempt).is_none())
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            self.cancel_retry(&id, cx);
        }
    }

    pub(crate) fn stop_profile_retries(&mut self, profile: &str, cx: &mut Context<Self>) {
        let ids: Vec<_> = self
            .recovery
            .targets
            .iter()
            .filter(|(_, s)| s.connection_id == profile)
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            self.cancel_retry(&id, cx);
            self.recovery.remove(&id);
        }
    }

    pub(super) fn retry_bar(
        &self,
        id: &str,
        theme: &KunTheme,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let retry = self.recovery.pending.get(id)?;
        let (attempt, limit, sec) = (retry.attempt, retry.limit, retry.countdown);
        let label = match (english(), sec) {
            (false, 0) => format!("正在重连 · {attempt}/{limit}"),
            (false, _) => format!("{sec} 秒后重连 · {attempt}/{limit}"),
            (true, 0) => format!("Reconnecting · {attempt}/{limit}"),
            (true, _) => format!("Retry in {sec}s · {attempt}/{limit}"),
        };
        let now_id = id.to_owned();
        let cancel_id = id.to_owned();
        let token = retry.token;
        Some(
            div()
                .flex_shrink_0()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(5.))
                .px(px(9.))
                .py(px(5.))
                .bg(theme.primary_soft)
                .child(
                    div()
                        .flex_1()
                        .min_w(px(104.))
                        .text_xs()
                        .text_color(theme.accent_text())
                        .child(label),
                )
                .when(sec > 0, |el| {
                    el.child(
                        micro_button(
                            SharedString::from(format!("retry-now-{id}")),
                            tr("立即重试"),
                        )
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(RetryDue {
                                pane: now_id.clone(),
                                token,
                            })
                        })),
                    )
                })
                .child(
                    micro_button(SharedString::from(format!("retry-cancel-{id}")), tr("取消"))
                        .on_click(cx.listener(move |ws, _, _, cx| {
                            ws.cancel_retry(&cancel_id, cx);
                        })),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::connections::ConnectedProfiles;
    use crate::theme::ThemeMode;
    use gpui_kit::{
        AppContext, Entity, TestAppContext, VisualTestContext, WeakEntity, base::Root,
        test::TestWindowExt,
    };
    use kun_core::{ConfigStore, HostKeyConflict, HostKeyConflictKind, InProcessBackend};
    use kun_terminal::{PtyError, PtyEvent, TerminalTransport};
    use std::sync::{Arc, Mutex};

    #[test]
    fn reconnect_only_follows_network_failures_and_clamps_backoff() {
        let settings = ReconnectSettings::default();
        assert!(!settings.enabled);
        assert_eq!(
            (1..=6).map(|n| settings.delay(n)).collect::<Vec<_>>(),
            vec![Some(2), Some(4), Some(8), Some(16), Some(30), None]
        );
        assert_eq!(
            ReconnectSettings {
                attempts: u32::MAX,
                initial_seconds: 90,
                max_seconds: 60,
                enabled: true
            }
            .delay(20),
            Some(90)
        );
        for why in [
            "exited (0)",
            "closed",
            "disconnected",
            exit::IDLE_LOGOUT,
            exit::REMOTE_CLOSED,
            "terminated by signal INT",
        ] {
            assert!(!lost(why));
        }
        assert!(lost(exit::KEEPALIVE_TIMEOUT));
        assert!(lost(exit::NETWORK_LOST));
        assert!(!transient(&CoreError::Auth("Connection reset".into())));
        assert!(!transient(&CoreError::Internal(
            "authentication failed: Connection reset".into()
        )));
        assert!(!transient(&CoreError::HostKeyConflict(HostKeyConflict {
            kind: HostKeyConflictKind::Mismatch,
            node_name: String::new(),
            host: "test".into(),
            port: 22,
            key_type: String::new(),
            fingerprint: String::new(),
            message: "Connection reset".into(),
            hop_index: None,
            total_hops: None,
        })));
    }

    #[derive(Default)]
    struct Sink(Mutex<Vec<u8>>);
    impl TerminalTransport for Sink {
        fn write(&self, data: &[u8]) -> Result<(), PtyError> {
            self.0.lock().unwrap().extend_from_slice(data);
            Ok(())
        }
        fn resize(&self, _: u16, _: u16) -> Result<(), PtyError> {
            Ok(())
        }
        fn close(&self) {}
    }
    fn session(id: &str) -> SessionInfo {
        SessionInfo {
            id: id.into(),
            connection_id: "test".into(),
            mode: "ssh".into(),
            host: "test.invalid".into(),
            ssh_port: 22,
            username: "user".into(),
            name: "Test".into(),
            ..Default::default()
        }
    }

    fn disconnected(
        cx: &mut TestAppContext,
        enabled: Option<bool>,
    ) -> (
        Entity<TerminalWorkspace>,
        tempfile::TempDir,
        &mut VisualTestContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let config = ConfigStore::at(dir.path().join("config.json"));
        config
            .save_connection(Connection {
                id: "test".into(),
                name: "Test".into(),
                host: "test.invalid".into(),
                port: 22,
                username: "user".into(),
                auto_reconnect: enabled,
                ..Default::default()
            })
            .unwrap();
        cx.update(|cx| {
            cx.set_global(DesktopRuntime::with_config(config));
            cx.set_global(ConnectedProfiles::default());
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
        });
        let (tx, rx) = async_channel::unbounded();
        let mut holder = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let ws = cx.new(|cx| {
                let mut ws = TerminalWorkspace::new(
                    Arc::new(InProcessBackend::new()),
                    ThemeMode::Light,
                    14.,
                    Default::default(),
                    WeakEntity::new_invalid(),
                    window,
                    cx,
                );
                let pane = ws.mount_pane(
                    "pane".into(),
                    session("old"),
                    Arc::new(Sink::default()),
                    Some(rx),
                    cx,
                );
                ws.recovery.attached("pane", &session("old"));
                ws.insert_tab("pane".into(), pane, "Test".into(), window, cx);
                ws
            });
            ws.update(cx, |_, cx| {
                cx.subscribe(&cx.entity(), |ws, _, due: &RetryDue, cx| {
                    ws.begin_retry(due, cx);
                })
                .detach();
            });
            holder = Some(ws.clone());
            Root::new(ws, window, cx)
        });
        cx.update(|window, cx| window.render_frame(cx));
        tx.try_send(PtyEvent::Data(b"original output\r\n".to_vec()))
            .unwrap();
        tx.try_send(PtyEvent::Exit(exit::NETWORK_LOST.into()))
            .unwrap();
        cx.run_until_parked();
        (holder.unwrap(), dir, cx)
    }

    #[gpui_kit::test]
    fn failed_dial_retries_once_then_success_preserves_output_without_replaying_input(
        cx: &mut TestAppContext,
    ) {
        let (ws, _dir, cx) = disconnected(cx, Some(true));
        ws.read_with(cx, |ws, _| {
            assert_eq!(ws.recovery.pending["pane"].countdown, 2)
        });
        cx.executor().advance_clock(Duration::from_secs(1));
        ws.read_with(cx, |ws, _| {
            assert_eq!(ws.recovery.pending["pane"].countdown, 1)
        });
        cx.executor().advance_clock(Duration::from_secs(1));
        ws.update(cx, |ws, cx| {
            assert!(ws.is_connecting("pane", cx));
            assert!(ws.retry_token("pane").is_some());
            ws.retry_failed(
                "pane",
                &CoreError::Ssh("SSH 握手失败: Connection refused".into()),
                cx,
            );
            assert_eq!(ws.recovery.pending["pane"].countdown, 4);
        });
        cx.update(|window, app| {
            window.render_frame(app);
            window.click("retry-now-pane", app);
        });
        cx.run_until_parked();
        let (_tx, rx) = async_channel::unbounded();
        let sink = Arc::new(Sink::default());
        ws.update(cx, |ws, cx| {
            assert!(ws.is_connecting("pane", cx));
            assert!(ws.attach_pane("pane", (session("fresh"), sink.clone(), rx), Ok(None), cx));
            assert!(ws.recovery.pending.is_empty());
        });
        cx.executor().advance_clock(Duration::from_secs(20));
        ws.read_with(cx, |ws, cx| {
            let view = ws.panes["pane"].read(cx);
            assert_eq!(view.session_id, "fresh");
            assert_eq!(view.status, TerminalSessionStatus::Active);
            assert!(view.ai_context().contains("original output"));
            assert_eq!(ws.tabs.len(), 1);
        });
        assert!(sink.0.lock().unwrap().is_empty());
    }

    #[gpui_kit::test]
    fn cancel_retry_disarms_countdown_and_inflight_replies(cx: &mut TestAppContext) {
        let (ws, _dir, cx) = disconnected(cx, Some(true));
        cx.update(|window, app| {
            window.render_frame(app);
            window.click("retry-cancel-pane", app);
        });
        cx.executor().advance_clock(Duration::from_secs(10));
        ws.update(cx, |ws, cx| {
            assert!(ws.recovery.pending.is_empty());
            assert!(!ws.is_connecting("pane", cx));
            ws.schedule_retry("pane", 1, cx);
            let due = RetryDue {
                pane: "pane".into(),
                token: ws.recovery.pending["pane"].token,
            };
            assert!(ws.begin_retry(&due, cx).is_some());
            assert!(ws.begin_retry(&due, cx).is_none());
            assert!(ws.cancel_retry("pane", cx));
            assert_eq!(ws.retry_token("pane"), None);
            assert!(ws.start_manual_reconnect("pane", "test", None, cx));
            assert!(ws.begin_retry(&due, cx).is_none());
        });
    }

    #[gpui_kit::test]
    fn defaults_off_and_endpoint_change_or_authentication_stops_retries(cx: &mut TestAppContext) {
        let (ws, dir, cx) = disconnected(cx, None);
        let config = ConfigStore::at(dir.path().join("config.json"));
        let mut settings = config.load_readonly().state.settings;
        settings.ssh_reconnect.enabled = true;
        config
            .save_preferences(&settings, &["sshReconnect"])
            .unwrap();
        ws.update(cx, |ws, cx| {
            assert!(ws.recovery.pending.is_empty());
            ws.schedule_retry("pane", 1, cx);
            let due = RetryDue {
                pane: "pane".into(),
                token: ws.recovery.pending["pane"].token,
            };
            assert!(ws.begin_retry(&due, cx).is_some());
            ws.retry_failed("pane", &CoreError::Auth("invalid".into()), cx);
            assert!(ws.recovery.pending.is_empty());
            ws.schedule_retry("pane", 1, cx);
            let mut conn = config.load_readonly().state.connections.remove(0);
            conn.port = 2022;
            config.save_connection(conn).unwrap();
            let due = RetryDue {
                pane: "pane".into(),
                token: ws.recovery.pending["pane"].token,
            };
            assert!(ws.begin_retry(&due, cx).is_none());
            assert!(!ws.is_connecting("pane", cx));
        });
    }
}
