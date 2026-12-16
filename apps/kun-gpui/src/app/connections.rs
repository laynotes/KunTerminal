use std::collections::HashMap;
use std::sync::Arc;

use async_channel::Receiver;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{App, AppContext, Context, Entity, FocusHandle, Window};
use kun_core::sftp::{Directory, FtpConnection, RemotePath, SftpConnection};
use kun_core::{CoreError, HostKeyConflict};
use kun_proto::{Connection, ConnectionTestResult, SessionInfo};
use kun_terminal::{PtyEvent, TerminalTransport};

use super::sftp::{RemoteClient, Side, endpoint_name};
use super::{Feedback, KunTerminalApp, MainTab};
use crate::i18n::{Message, tr};
use crate::terminal_view::TerminalSessionStatus;
use crate::views::connections::ConnectionEditor;

#[derive(Default)]
pub(crate) struct ConnectedProfiles {
    ids: Vec<String>,
    pending: Option<gpui_kit::Task<()>>,
}

impl gpui_kit::Global for ConnectedProfiles {}

impl ConnectedProfiles {
    // The daemon's List request opens a socket. Keep it off the render path
    // and drop obsolete reads when a newer session change supersedes them.
    pub(crate) fn refresh(cx: &mut App) {
        let backend = cx
            .global::<crate::persistence::DesktopRuntime>()
            .backend
            .clone();
        let pending = cx.spawn(async move |cx| {
            let ids = cx
                .background_executor()
                .spawn(async move { backend.connected_connection_ids() })
                .await;
            cx.update_global::<Self, _>(|profiles, _| profiles.ids = ids);
        });
        cx.global_mut::<Self>().pending = Some(pending);
    }
}

#[derive(Clone)]
pub(crate) enum ConnectionAction {
    Filter(Option<String>),
    OpenLocal,
    New,
    Edit(String),
    Duplicate(String),
    Delete(String),
    Disconnect(String),
    Run(String, SshOperation),
    SetKeyAuth(bool),
    TestDraft,
    Save,
    Confirm,
    Cancel,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SshOperation {
    Test,
    Connect,
    Sftp(Side),
    IdeFiles,
    IdeTerminal,
}

pub(crate) struct SshRequest {
    conn: Connection,
    operation: SshOperation,
    origin: SshOrigin,
}

#[derive(Clone, PartialEq, Eq)]
enum SshOrigin {
    List,
    Editor,
    Terminal(String),
}

enum SshOutcome {
    Tested(ConnectionTestResult),
    Connected(SessionInfo, Arc<dyn TerminalTransport>, Receiver<PtyEvent>),
    Sftp(Side, RemoteClient, RemotePath, Result<Directory<RemotePath>, CoreError>),
    IdeFiles(SftpConnection, Directory<RemotePath>),
}

pub(crate) enum ConnectionConfirmation {
    Delete {
        connection: Connection,
        active: bool,
    },
    HostKey {
        request: Box<SshRequest>,
        conflict: HostKeyConflict,
    },
}

pub(crate) struct ConnectionUi {
    pub search: Entity<InputState>,
    pub group: Option<String>,
    pub editor: Option<ConnectionEditor>,
    pub confirmation: Option<ConnectionConfirmation>,
    pub modal_focus: FocusHandle,
    pub progress: Option<&'static str>,
    pub feedback: Option<Feedback>,
    pending_host_keys: HashMap<String, ConnectionConfirmation>,
    return_focus: Option<FocusHandle>,
}

impl ConnectionUi {
    pub(super) fn new(window: &mut Window, cx: &mut Context<KunTerminalApp>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx));
        crate::i18n::placeholder(&search, "搜索别名、主机或用户名", window, cx);
        cx.subscribe(&search, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        Self {
            search,
            group: None,
            editor: None,
            confirmation: None,
            modal_focus: cx.focus_handle(),
            progress: None,
            feedback: None,
            pending_host_keys: HashMap::new(),
            return_focus: None,
        }
    }
}

pub(crate) fn is_ftp(conn: &Connection) -> bool {
    let protocol = conn.protocol.trim();
    protocol.eq_ignore_ascii_case("ftp") || (protocol.is_empty() && conn.port == 21)
}

pub(crate) fn group_name(conn: &Connection) -> &str {
    // Filter by the stored group key even when the display language changes.
    conn.group.trim()
}

impl KunTerminalApp {
    pub(crate) fn handle_connection_action(
        &mut self,
        action: ConnectionAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.connection_ui.progress.is_some()
            && !matches!(
                action,
                ConnectionAction::Filter(_) | ConnectionAction::OpenLocal
            )
        {
            return;
        }

        match action {
            ConnectionAction::Filter(group) => self.connection_ui.group = group,
            ConnectionAction::OpenLocal => {
                self.current_tab = MainTab::Terminal;
                self.terminal_workspace
                    .update(cx, |ws, cx| ws.open_new_local_tab(window, cx));
            }
            ConnectionAction::New => self.open_connection_editor(
                Connection {
                    port: 22,
                    protocol: "ssh".into(),
                    ..Connection::default()
                },
                window,
                cx,
            ),
            ConnectionAction::Edit(id) => {
                if let Some(connection) = self.saved_connection(&id).cloned() {
                    self.open_connection_editor(connection, window, cx);
                }
            }
            ConnectionAction::Duplicate(id) => {
                if let Some(mut connection) = self.saved_connection(&id).cloned() {
                    connection.id.clear();
                    connection.name.push_str(tr(" 副本"));
                    connection.last_connected.clear();
                    connection.status = "disconnected".into();
                    self.open_connection_editor(connection, window, cx);
                }
            }
            ConnectionAction::Delete(id) => {
                if let Some(connection) = self.saved_connection(&id).cloned() {
                    let active = self
                        .with_sftp_profiles(self.backend.connected_connection_ids())
                        .contains(&id);
                    self.show_connection_confirmation(
                        ConnectionConfirmation::Delete { connection, active },
                        window,
                        cx,
                    );
                }
            }
            ConnectionAction::Disconnect(id) => {
                if let Some(connection) = self.saved_connection(&id) {
                    let name = connection.name.clone();
                    self.backend.close_by_connection_id(&id);
                    cx.global::<crate::persistence::DesktopRuntime>()
                        .port_forwards
                        .stop_for_connection(&id);
                    self.terminal_workspace.update(cx, |ws, cx| {
                        ws.sync_port_forward_ticker(cx);
                        cx.notify();
                    });
                    ConnectedProfiles::refresh(cx);
                    self.close_sftp_profile(&id, cx);
                    self.report_connection_result(true, Message::Named("已断开", name), false, cx);
                }
            }
            ConnectionAction::Run(id, operation) => {
                if let Some(conn) = self.saved_connection(&id).cloned() {
                    let operation = if operation == SshOperation::Connect && is_ftp(&conn) {
                        if !self.sftp.can_choose_server(Side::Right) { return; }
                        self.open_sftp_page(window, cx);
                        self.current_tab = MainTab::Sftp;
                        SshOperation::Sftp(Side::Right)
                    } else {
                        operation
                    };
                    if operation == SshOperation::Connect {
                        self.connect_in_new_tab(conn, window, cx);
                    } else {
                        self.run_ssh(
                            SshRequest {
                                conn,
                                operation,
                                origin: SshOrigin::List,
                            },
                            None,
                            window,
                            cx,
                        );
                    }
                }
            }
            ConnectionAction::SetKeyAuth(use_key) => {
                if let Some(editor) = &mut self.connection_ui.editor {
                    editor.use_key = use_key;
                    editor.feedback = None;
                }
            }
            ConnectionAction::Save | ConnectionAction::TestDraft => {
                let Some(editor) = &self.connection_ui.editor else {
                    return;
                };
                match editor.connection(cx) {
                    Ok(conn) if matches!(action, ConnectionAction::Save) => {
                        self.save_connection(conn, window, cx);
                    }
                    Ok(conn) => self.run_ssh(
                        SshRequest {
                            conn,
                            operation: SshOperation::Test,
                            origin: SshOrigin::Editor,
                        },
                        None,
                        window,
                        cx,
                    ),
                    Err(message) => self.report_connection_result(false, message.into(), true, cx),
                }
            }
            ConnectionAction::Confirm => self.confirm_connection_action(window, cx),
            ConnectionAction::Cancel => {
                if let Some(confirmation) = self.connection_ui.confirmation.take() {
                    if let ConnectionConfirmation::HostKey { request, .. } = confirmation {
                        self.report_ssh_result(
                            &request,
                            false,
                            "已取消主机指纹确认".into(),
                            cx,
                        );
                    }
                } else {
                    self.connection_ui.editor = None;
                }
                self.restore_connection_focus(window, cx);
            }
        }
        self.present_ssh_confirmation(window, cx);
        cx.notify();
    }

    fn saved_connection(&self, id: &str) -> Option<&Connection> {
        self.config_info
            .state
            .connections
            .iter()
            .find(|conn| conn.id == id)
    }

    pub(crate) fn saved_ssh_connection(&self, id: &str) -> Option<Connection> {
        self.saved_connection(id)
            .filter(|conn| !conn.id.is_empty() && !is_ftp(conn))
            .cloned()
    }

    pub(crate) fn saved_ssh_connections(&self) -> Vec<Connection> {
        self.config_info
            .state
            .connections
            .iter()
            .filter(|conn| !conn.id.is_empty() && !is_ftp(conn))
            .cloned()
            .collect()
    }

    pub(crate) fn resolved_ssh_connection(&self, id: &str) -> Option<(Connection, i32)> {
        let conn = self.saved_ssh_connection(id)?;
        let resolved = self.config_store.resolve_connection_with_secrets(conn);
        Some((resolved, self.config_info.state.settings.keepalive))
    }

    pub(super) fn active_connection_ids(&self, cx: &App) -> Vec<String> {
        self.with_sftp_profiles(cx.global::<ConnectedProfiles>().ids.clone())
    }

    fn with_sftp_profiles(&self, mut ids: Vec<String>) -> Vec<String> {
        for side in [Side::Left, Side::Right] {
            if let Some(connection) = &self.sftp.pane(side).remote && !ids.contains(&connection.id) {
                ids.push(connection.id.clone());
            }
        }
        ids
    }

    pub(crate) fn terminal_picker_profiles(
        &self,
        cx: &App,
    ) -> (&[Connection], Vec<String>, Vec<String>) {
        let workspace = self.terminal_workspace.read(cx);
        (
            &self.config_info.state.connections,
            workspace.ssh_profiles(TerminalSessionStatus::Active, cx),
            workspace.ssh_profiles(TerminalSessionStatus::Connecting, cx),
        )
    }

    pub(crate) fn open_terminal_from_picker(
        &mut self,
        connection_id: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let handled = self.terminal_workspace.update(cx, |ws, cx| {
            let found = ws.focus_existing_session(connection_id, window, cx);
            if connection_id.is_none() && !found {
                ws.open_new_local_tab(window, cx);
            }
            found || connection_id.is_none()
        });
        if !handled && let Some(id) = connection_id {
            self.duplicate_terminal(id, window, cx);
        }
    }

    fn connect_in_new_tab(
        &mut self,
        conn: Connection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.current_tab = MainTab::Terminal;
        self.terminal_workspace
            .update(cx, |ws, cx| ws.open_connecting_ssh(conn, window, cx));
    }

    pub(crate) fn connect_ssh_pane(
        &mut self,
        pane_id: String,
        conn: Connection,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.run_ssh(
            SshRequest {
                conn,
                operation: SshOperation::Connect,
                origin: SshOrigin::Terminal(pane_id),
            },
            None,
            window,
            cx,
        );
    }

    pub(crate) fn reconnect_terminal(
        &mut self,
        pane_id: String,
        connection_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.connection_ui.confirmation.is_some() {
            return;
        }
        let started = self
            .terminal_workspace
            .update(cx, |ws, cx| ws.start_reconnect(&pane_id, connection_id, cx));
        if !started {
            return;
        }
        if let Some(conn) = self.saved_ssh_connection(connection_id) {
            self.connect_ssh_pane(pane_id, conn, window, cx);
        } else {
            self.terminal_workspace.update(cx, |ws, cx| {
                ws.ssh_failed(&pane_id, tr("原连接配置已移除，无法重连"), cx)
            });
        }
    }

    pub(crate) fn duplicate_terminal(&mut self, connection_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.connection_ui.confirmation.is_some() {
            return;
        }
        if let Some(conn) = self.saved_ssh_connection(connection_id) {
            self.connect_in_new_tab(conn, window, cx);
        } else {
            self.push_log("warning", "原连接配置已移除，无法复制终端。", cx);
        }
    }

    pub(super) fn begin_ide_request(&mut self, id: &str, terminal: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.connection_ui.progress.is_some() || self.connection_ui.confirmation.is_some() { return; }
        if let Some(conn) = self.saved_connection(id).filter(|conn| !is_ftp(conn)).cloned() {
            let operation = if terminal { SshOperation::IdeTerminal } else { SshOperation::IdeFiles };
            self.run_ssh(SshRequest { conn, operation, origin: SshOrigin::List }, None, window, cx);
        }
    }

    fn open_connection_editor(
        &mut self,
        connection: Connection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.connection_ui.return_focus = window.focused(cx);
        let editor = ConnectionEditor::new(connection, window, cx);
        editor.focus(window, cx);
        self.connection_ui.editor = Some(editor);
    }

    fn show_connection_confirmation(
        &mut self,
        confirmation: ConnectionConfirmation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.connection_ui.editor.is_none() {
            self.connection_ui.return_focus = window.focused(cx);
        }
        self.connection_ui.confirmation = Some(confirmation);
        window.focus(&self.connection_ui.modal_focus, cx);
    }

    pub(super) fn present_ssh_confirmation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.connection_ui.pending_host_keys.is_empty() {
            return;
        }
        // A background handshake must never interrupt another tab or replace
        // a prompt. Discard queued prompts as soon as their pane is closed.
        let workspace = self.terminal_workspace.read(cx);
        self.connection_ui
            .pending_host_keys
            .retain(|id, _| workspace.is_connecting(id, cx));
        if self.current_tab == MainTab::Terminal
            && self.connection_ui.confirmation.is_none()
            && self.connection_ui.editor.is_none()
            && self.connection_ui.progress.is_none()
            && let Some(id) = workspace.active_pane_id()
            && let Some(prompt) = self.connection_ui.pending_host_keys.remove(id)
        {
            self.show_connection_confirmation(prompt, window, cx);
        }
    }

    fn restore_connection_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = &self.connection_ui.editor {
            editor.focus(window, cx);
        } else if let Some(focus) = self.connection_ui.return_focus.take() {
            window.focus(&focus, cx);
        } else {
            window.blur(cx);
        }
        self.focus_sftp_conflict(window, cx);
    }

    fn save_connection(&mut self, conn: Connection, window: &mut Window, cx: &mut Context<Self>) {
        let saved = match self.config_store.save_connection(conn) {
            Ok(saved) => saved,
            Err(err) => {
                self.report_connection_result(false, Message::Failure("保存失败。", err.to_string()), true, cx);
                return;
            }
        };
        let message = Message::Named("已保存", saved.name.clone());
        let connections = &mut self.config_info.state.connections;
        if let Some(slot) = connections.iter_mut().find(|conn| conn.id == saved.id) {
            *slot = saved;
        } else {
            connections.push(saved);
        }
        self.config_info.loaded_from_disk = true;
        self.config_info.warning = None;
        self.connection_ui.editor = None;
        self.reset_missing_connection_group();
        self.restore_connection_focus(window, cx);
        self.report_connection_result(true, message, false, cx);
    }

    fn reset_missing_connection_group(&mut self) {
        if let Some(group) = &self.connection_ui.group
            && !self
                .config_info
                .state
                .connections
                .iter()
                .any(|conn| group_name(conn) == group)
        {
            self.connection_ui.group = None;
        }
    }

    fn confirm_connection_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(confirmation) = self.connection_ui.confirmation.take() else {
            return;
        };
        self.restore_connection_focus(window, cx);
        match confirmation {
            ConnectionConfirmation::HostKey { request, conflict } => {
                self.run_ssh(*request, Some(conflict.fingerprint), window, cx);
            }
            ConnectionConfirmation::Delete { connection, .. } => {
                let id = connection.id;
                match self.config_store.delete_connection(&id) {
                    Ok(()) => {
                        self.config_info
                            .state
                            .connections
                            .retain(|conn| conn.id != id);
                        self.config_info
                            .state
                            .port_forwards
                            .retain(|rule| rule.connection_id != id);
                        self.backend.close_by_connection_id(&id);
                        cx.global::<crate::persistence::DesktopRuntime>()
                            .port_forwards
                            .stop_for_connection(&id);
                        self.terminal_workspace
                            .update(cx, |ws, cx| ws.remove_connection_port_forwards(&id, cx));
                        ConnectedProfiles::refresh(cx);
                        self.close_sftp_profile(&id, cx);
                        self.reset_missing_connection_group();
                        self.report_connection_result(
                            true,
                            Message::Named("已删除", connection.name),
                            false,
                            cx,
                        );
                    }
                    Err(err) => {
                        self.report_connection_result(false, Message::Failure("删除失败。", err.to_string()), false, cx)
                    }
                }
            }
        }
    }

    fn run_ssh(
        &mut self,
        request: SshRequest,
        fingerprint: Option<String>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let progress = match (fingerprint.is_some(), request.operation) {
            (true, _) => "正在验证主机指纹…",
            (false, SshOperation::Test) => "正在测试连接…",
            (false, SshOperation::Connect) => "正在建立 SSH 会话…",
            (false, SshOperation::Sftp(_) | SshOperation::IdeFiles) => "正在建立文件连接…",
            (false, SshOperation::IdeTerminal) => "正在建立 IDE 终端…",
        };
        let (cols, rows) = if let SshOrigin::Terminal(pane_id) = &request.origin {
            let workspace = self.terminal_workspace.read(cx);
            if !workspace.is_connecting(pane_id, cx) {
                return;
            }
            let Some(size) = workspace.pane_size(pane_id, cx) else { return };
            size
        } else {
            self.connection_ui.progress = Some(progress);
            // The embedded IDE terminal is created after its SSH connection.
            (100, 30)
        };
        if matches!(request.operation, SshOperation::IdeFiles | SshOperation::IdeTerminal) {
            self.ide.busy = true;
            self.ide.message = None;
        }
        if let SshOperation::Sftp(side) = request.operation {
            let pane = self.sftp.pane_mut(side);
            pane.connecting = true;
            pane.feedback = None;
        } else if request.origin == SshOrigin::Editor
            && let Some(editor) = &mut self.connection_ui.editor
        {
            editor.feedback = None;
        } else {
            self.connection_ui.feedback = None;
        }
        let store = self.config_store.clone();
        let backend = Arc::clone(&self.backend);
        let worker_backend = Arc::clone(&backend);
        let keepalive = self.config_info.state.settings.keepalive;

        let work = cx.background_spawn(async move {
            let outcome = (|| {
                let conn = store.resolve_connection_with_secrets(request.conn.clone());
                if let Some(fingerprint) = fingerprint {
                    worker_backend.accept_known_host(&conn, &fingerprint)?;
                }
                match request.operation {
                    SshOperation::Test if is_ftp(&conn) => {
                        let started = std::time::Instant::now();
                        FtpConnection::connect(&conn)?;
                        Ok(SshOutcome::Tested(ConnectionTestResult { ok: true, message: "FTP 登录成功".into(), protocol: "ftp".into(), latency: format!("{} ms", started.elapsed().as_millis()) }))
                    }
                    SshOperation::Test => worker_backend
                        .test_connection(&conn)
                        .map(SshOutcome::Tested),
                    SshOperation::Connect | SshOperation::IdeTerminal => worker_backend
                        .create_ssh_session(&conn, keepalive, cols, rows)
                        .map(|(info, transport, rx)| SshOutcome::Connected(info, transport, rx)),
                    SshOperation::IdeFiles => {
                        let client = worker_backend.open_sftp(&conn, keepalive)?;
                        let directory = client.list(&RemotePath::from("."))?;
                        Ok(SshOutcome::IdeFiles(client, directory))
                    }
                    SshOperation::Sftp(side) => {
                        let (client, home) = if is_ftp(&conn) {
                            let (client, home) = FtpConnection::connect(&conn)?;
                            (RemoteClient::Ftp(client), home)
                        } else {
                            (RemoteClient::Sftp(worker_backend.open_sftp(&conn, keepalive)?), RemotePath::from("."))
                        };
                        let directory = match &client {
                            RemoteClient::Sftp(client) => client.list(&home),
                            RemoteClient::Ftp(client) => client.list(&home),
                        };
                        Ok(SshOutcome::Sftp(side, client, home, directory))
                    }
                }
            })();
            (request, outcome)
        });

        cx.spawn_in(window, async move |this, cx| {
            let (request, outcome) = work.await;
            let session_id = match &outcome {
                Ok(SshOutcome::Connected(info, _, _)) => Some(info.id.clone()),
                _ => None,
            };
            if this
                .update_in(cx, |this, window, cx| {
                    this.finish_ssh(request, outcome, window, cx)
                })
                .is_err()
                && let Some(session_id) = session_id
            {
                let _ = backend.close_session(&session_id);
            }
        })
        .detach();
    }

    fn finish_ssh(
        &mut self,
        request: SshRequest,
        outcome: Result<SshOutcome, CoreError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let SshOrigin::Terminal(pane_id) = &request.origin {
            if !self.terminal_workspace.read(cx).is_connecting(pane_id, cx) {
                if let Ok(SshOutcome::Connected(info, _, _)) = outcome {
                    let _ = self.backend.close_session(&info.id);
                    ConnectedProfiles::refresh(cx);
                }
                return;
            }
        } else {
            self.connection_ui.progress = None;
        }
        if matches!(request.operation, SshOperation::IdeFiles | SshOperation::IdeTerminal) { self.ide.busy = false; }
        if let SshOperation::Sftp(side) = request.operation {
            self.sftp.pane_mut(side).connecting = false;
        }
        match outcome {
            Ok(SshOutcome::Tested(result)) => {
                let message = Message::Test(result.message, result.latency);
                self.report_ssh_result(&request, result.ok, message, cx);
            }
            Ok(SshOutcome::Connected(info, transport, rx)) => {
                if request.operation == SshOperation::IdeTerminal {
                    self.set_ide_terminal(info, transport, rx, window, cx);
                } else if let SshOrigin::Terminal(pane_id) = &request.origin {
                    let session_id = info.id.clone();
                    let connected = self.terminal_workspace.update(cx, |ws, cx| {
                        ws.attach_pane(pane_id, info, transport, rx, cx)
                    });
                    if connected {
                        let conn_id = request.conn.id.clone();
                        self.record_connection_time(&conn_id, cx);
                        self.push_log(
                            "success",
                            Message::Named("SSH 已连接到", request.conn.name),
                            cx,
                        );
                        if let Some((resolved_conn, keepalive)) =
                            self.resolved_ssh_connection(&conn_id)
                        {
                            self.terminal_workspace.update(cx, |ws, cx| {
                                ws.auto_start_port_forwards(resolved_conn, keepalive, window, cx);
                            });
                        }
                    } else {
                        let _ = self.backend.close_session(&session_id);
                    }
                } else {
                    let _ = self.backend.close_session(&info.id);
                }
                ConnectedProfiles::refresh(cx);
            }
            Ok(SshOutcome::IdeFiles(client, directory)) => {
                self.record_connection_time(&request.conn.id, cx);
                self.set_ide_connection(request.conn, client, directory, cx);
            }
            Ok(SshOutcome::Sftp(side, client, home, directory)) => {
                self.record_connection_time(&request.conn.id, cx);
                self.set_sftp_connection(side, request.conn, client, home, directory, window, cx);
            }
            Err(CoreError::HostKeyConflict(conflict)) => {
                let origin = request.origin.clone();
                let prompt = ConnectionConfirmation::HostKey {
                    request: Box::new(request),
                    conflict,
                };
                if let SshOrigin::Terminal(pane_id) = origin {
                    self.connection_ui.pending_host_keys.insert(pane_id, prompt);
                } else {
                    self.show_connection_confirmation(prompt, window, cx);
                }
            }
            Err(err) => {
                let detail = err.to_string();
                let message = match request.operation {
                    SshOperation::Sftp(side) => Message::EndpointFailure {
                        switching: self.sftp.pane(side).remote.is_some(),
                        name: endpoint_name(&request.conn).to_owned(),
                        detail,
                    },
                    SshOperation::Test => Message::Failure("测试连接失败。", detail),
                    SshOperation::Connect => Message::Failure("建立 SSH 会话失败。", detail),
                    SshOperation::IdeFiles => Message::Failure("建立文件连接失败。", detail),
                    SshOperation::IdeTerminal => Message::Failure("建立 IDE 终端失败。", detail),
                };
                self.report_ssh_result(&request, false, message, cx);
            }
        }
        self.present_ssh_confirmation(window, cx);
        cx.notify();
    }

    fn record_connection_time(&mut self, id: &str, cx: &mut Context<Self>) {
        let time = jiff::ZonedDateTime::now()
            .strftime("%Y-%m-%d %H:%M")
            .to_string();
        if let Err(err) = self.config_store.touch_connection(id, &time) {
            self.push_log("warning", Message::Failure("写入最近连接时间失败。", err.to_string()), cx);
        }
        if let Some(conn) = self
            .config_info
            .state
            .connections
            .iter_mut()
            .find(|conn| conn.id == id)
        {
            conn.last_connected = time;
        }
    }

    fn report_ssh_result(
        &mut self,
        request: &SshRequest,
        success: bool,
        message: Message,
        cx: &mut Context<Self>,
    ) {
        if matches!(request.operation, SshOperation::IdeFiles | SshOperation::IdeTerminal) {
            self.push_log(if success { "success" } else { "danger" }, message.clone(), cx);
            self.ide.feedback(success, message);
        } else if let SshOperation::Sftp(side) = request.operation {
            self.report_endpoint_result(side, success, message, cx);
        } else if let SshOrigin::Terminal(pane_id) = &request.origin {
            let text = message.text();
            self.terminal_workspace.update(cx, |ws, cx| {
                ws.ssh_failed(pane_id, &text, cx);
            });
            self.push_log("danger", message, cx);
        } else {
            self.report_connection_result(
                success,
                message,
                request.origin == SshOrigin::Editor,
                cx,
            );
        }
    }

    fn report_connection_result(
        &mut self,
        success: bool,
        message: Message,
        in_editor: bool,
        cx: &mut Context<Self>,
    ) {
        self.push_log(if success { "success" } else { "danger" }, message.clone(), cx);
        let feedback = Some(Feedback { success, message });
        if in_editor && let Some(editor) = &mut self.connection_ui.editor {
            editor.feedback = feedback;
        } else {
            self.connection_ui.feedback = feedback;
        }
    }
}
