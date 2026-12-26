#[cfg(test)]
mod drag_tests;
mod organize;
pub(crate) use organize::{BatchAction, McpAccess};

use crate::feedback::{FormError, Timed};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{App, AppContext, Context, Entity, FocusHandle, Window};
use kun_core::session::AttachedTerminal;
use kun_core::sftp::{Directory, FtpConnection, RemotePath, SftpConnection};
use kun_core::{BastionDependents, CoreError, HostKeyConflict, JumpConnectStage};
use kun_proto::{
    Connection, ConnectionMarks, ConnectionTestResult, CustomCommand, JumpHostMode, PortForwardRule,
};

use super::sftp::{RemoteClient, Side, endpoint_name};
use super::{Feedback, KunTerminalApp, MainTab};
use crate::i18n::{Message, tr};
use crate::terminal_view::TerminalSessionStatus;
use crate::views::connections::marks::Mark;
use crate::views::connections::{ConnectionEditor, ConnectionTransfer, GroupEditor, group_color};

// Notify other windows without sharing a profile or any of its credentials.
struct MarksChanged {
    id: String,
    marks: ConnectionMarks,
}

impl gpui_kit::Global for MarksChanged {}

struct LastConnected {
    id: String,
    stamp: String,
}
impl gpui_kit::Global for LastConnected {}

struct DisconnectedProfile(String);
impl gpui_kit::Global for DisconnectedProfile {}

struct RetryOverrideChanged(String, Option<bool>);
impl gpui_kit::Global for RetryOverrideChanged {}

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

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum ConnectionFilter {
    #[default]
    All,
    Favorites,
    Connected,
    Group(String),
}

#[derive(Clone)]
pub(crate) enum ConnectionAction {
    Filter(ConnectionFilter),
    SetDraftMark(Mark, bool),
    OpenLocal,
    OpenGuide,
    OpenTransfer,
    ImportConnections,
    ExportConnections,
    New,
    NewInGroup(String),
    Edit(String),
    Duplicate(String),
    Delete(String),
    Disconnect(String),
    OpenOrConnect(String),
    Files(String),
    CopyHost(String),
    CopySsh(String),
    Run(String, SshOperation),
    SetKeyAuth(bool),
    SetLoginCommand(String),
    SetReconnect(Option<bool>),
    SetJumpMode(JumpHostMode),
    SetJumpHostId(String),
    SetGroupJumpHost(String, Option<String>),
    TestDraft,
    Save,
    OpenNewGroup,
    OpenRenameGroup(String),
    SaveGroupDialog,
    DeleteGroup(String),
    NewSharedForward(String),
    EditSharedForward(PortForwardRule),
    DeleteSharedForward(PortForwardRule),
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
    SftpDirectory(RemotePath),
}

enum SshOutcome {
    Tested(ConnectionTestResult),
    Connected(AttachedTerminal, Result<Option<CustomCommand>, CoreError>),
    Sftp(
        Side,
        RemoteClient,
        RemotePath,
        Result<Directory<RemotePath>, CoreError>,
    ),
    IdeFiles(SftpConnection, Directory<RemotePath>),
}

pub(crate) enum ConnectionConfirmation {
    Delete {
        connection: Connection,
        active: bool,
        dependents: BastionDependents,
    },
    DeleteGroup {
        name: String,
        connection_count: usize,
        shared_forward_count: usize,
        jump_host_name: Option<String>,
    },
    DeleteSharedForward {
        rule: PortForwardRule,
    },
    HostKey {
        request: Box<SshRequest>,
        conflict: HostKeyConflict,
    },
}

pub(crate) struct ConnectionUi {
    pub search: Entity<InputState>,
    pub filter: ConnectionFilter,
    pub table_focus: FocusHandle,
    pub table_scroll: gpui_kit::ScrollHandle,
    pub selected: std::collections::HashSet<String>,
    pub columns: crate::views::connections::columns::Columns,
    pub drag: crate::views::connections::drag::DragState,
    pub(crate) undo_move: Option<Timed<Vec<(String, String, String)>>>,
    selection_anchor: Option<String>,
    column_save: Option<gpui_kit::Task<()>>,
    batch_slots: Arc<tokio::sync::Semaphore>,
    pub editor: Option<ConnectionEditor>,
    pub group_editor: Option<GroupEditor>,
    pub transfer: Option<ConnectionTransfer>,
    pub confirmation: Option<ConnectionConfirmation>,
    pub modal_focus: FocusHandle,
    pub progress: Option<&'static str>,
    pub feedback: Option<Timed<Feedback>>,
    pending_host_keys: HashMap<String, ConnectionConfirmation>,
    return_focus: Option<FocusHandle>,
}

impl ConnectionUi {
    pub(super) fn new(window: &mut Window, cx: &mut Context<KunTerminalApp>) -> Self {
        organize::observe_changes(cx);
        cx.observe_global::<DisconnectedProfile>(|app, cx| {
            let id = cx.global::<DisconnectedProfile>().0.clone();
            app.terminal_workspace
                .update(cx, |ws, cx| ws.stop_profile_retries(&id, cx));
        })
        .detach();
        cx.observe_global::<RetryOverrideChanged>(|app, cx| {
            let RetryOverrideChanged(id, value) = cx.global::<RetryOverrideChanged>();
            if let Some(profile) = app
                .config_info
                .state
                .connections
                .iter_mut()
                .find(|c| c.id == *id)
            {
                profile.auto_reconnect = *value;
            }
            app.terminal_workspace
                .update(cx, |ws, cx| ws.recheck_retries(cx));
        })
        .detach();
        cx.observe_global::<LastConnected>(|app, cx| {
            let change = cx.global::<LastConnected>();
            if let Some(conn) = app
                .config_info
                .state
                .connections
                .iter_mut()
                .find(|c| c.id == change.id)
                && conn.last_connected != change.stamp
            {
                conn.last_connected.clone_from(&change.stamp);
                cx.notify();
            }
        })
        .detach();
        cx.observe_global::<MarksChanged>(|app, cx| {
            let change = cx.global::<MarksChanged>();
            if let Some(conn) = app
                .config_info
                .state
                .connections
                .iter_mut()
                .find(|c| c.id == change.id)
            {
                if let Some(editor) = &mut app.connection_ui.editor {
                    editor.sync_marks(&change.id, conn.marks, change.marks);
                }
                conn.marks = change.marks;
                app.terminal_workspace.update(cx, |_, cx| cx.notify());
                cx.notify();
            }
        })
        .detach();
        let search = cx.new(|cx| InputState::new(window, cx));
        crate::i18n::placeholder(&search, "搜索别名、主机或用户名", window, cx);
        cx.subscribe(&search, |app, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                app.connection_ui.clear_selection();
                cx.notify();
            }
        })
        .detach();
        Self {
            search,
            filter: ConnectionFilter::All,
            table_focus: cx.focus_handle(),
            table_scroll: gpui_kit::ScrollHandle::new(),
            selected: Default::default(),
            selection_anchor: None,
            undo_move: None,
            drag: Default::default(),
            columns: cx.global::<crate::persistence::DesktopRuntime>().columns(),
            column_save: None,
            batch_slots: Arc::new(tokio::sync::Semaphore::new(4)),
            editor: None,
            group_editor: None,
            transfer: None,
            confirmation: None,
            modal_focus: cx.focus_handle(),
            progress: None,
            feedback: None,
            pending_host_keys: HashMap::new(),
            return_focus: None,
        }
    }

    pub(crate) fn selected_group(&self) -> Option<&str> {
        match &self.filter {
            ConnectionFilter::Group(name) => Some(name.as_str()),
            _ => None,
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
    pub(crate) fn connection_target_changed(&mut self) {
        if let Some(editor) = &mut self.connection_ui.editor {
            editor.login_command.target_changed();
        }
    }

    pub(crate) fn clear_group_editor_error(&mut self) {
        if let Some(editor) = &mut self.connection_ui.group_editor {
            editor.error = None;
        }
    }

    pub(crate) fn handle_connection_action(
        &mut self,
        action: ConnectionAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.connection_ui.progress.is_some()
            && !matches!(
                action,
                ConnectionAction::Filter(_)
                    | ConnectionAction::OpenLocal
                    | ConnectionAction::OpenGuide
            )
        {
            return;
        }

        match action {
            ConnectionAction::Filter(filter) => {
                self.connection_ui.clear_selection();
                self.connection_ui.filter = filter;
                self.connection_ui.drag.rows.set_offset(Default::default());
                if !self.connection_ui.search.read(cx).is_composing() {
                    window.focus(&self.connection_ui.table_focus, cx);
                }
            }
            ConnectionAction::SetDraftMark(mark, enabled) => {
                if let Some(editor) = &mut self.connection_ui.editor {
                    editor.set_mark(mark, enabled);
                }
            }
            ConnectionAction::OpenLocal => {
                self.current_tab = MainTab::Terminal;
                self.terminal_workspace
                    .update(cx, |ws, cx| ws.open_new_local_tab(window, cx));
            }
            ConnectionAction::OpenGuide => self.open_interactive_guide(cx),
            ConnectionAction::OpenTransfer => {
                self.connection_ui.return_focus = window.focused(cx);
                let transfer = ConnectionTransfer::new(window, cx);
                transfer.focus(window, cx);
                self.connection_ui.transfer = Some(transfer);
            }
            ConnectionAction::ImportConnections => self.import_connections_dialog(cx),
            ConnectionAction::ExportConnections => self.export_connections_dialog(cx),
            ConnectionAction::New => {
                let default_group = self
                    .connection_ui
                    .selected_group()
                    .unwrap_or_default()
                    .to_owned();
                self.open_connection_editor(
                    Connection {
                        port: 22,
                        protocol: "ssh".into(),
                        group: default_group,
                        ..Connection::default()
                    },
                    window,
                    cx,
                );
            }
            ConnectionAction::NewInGroup(group) => self.open_connection_editor(
                Connection {
                    port: 22,
                    protocol: "ssh".into(),
                    group,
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
                    // Keep the production warning when copying a server.
                    connection.marks.favorite = false;
                    connection.marks.pinned = false;
                    connection.login_command_id.clear();
                    connection.mcp_allowed = false;
                    connection.mcp_policy = None;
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
                    let dependents = kun_core::bastion_dependents(
                        &id,
                        &self.config_info.state.connections,
                        &self.config_info.state.group_jump_hosts,
                    );
                    self.show_connection_confirmation(
                        ConnectionConfirmation::Delete {
                            connection,
                            active,
                            dependents,
                        },
                        window,
                        cx,
                    );
                }
            }
            ConnectionAction::Disconnect(id) => {
                if let Some(connection) = self.saved_connection(&id) {
                    let name = connection.name.clone();
                    cx.set_global(DisconnectedProfile(id.clone()));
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
            ConnectionAction::OpenOrConnect(id) => {
                if let Some(conn) = self.saved_connection(&id).cloned() {
                    if is_ftp(&conn) {
                        if !self.sftp.can_choose_server(Side::Right) {
                            return;
                        }
                        self.open_sftp_page(window, cx);
                        self.current_tab = MainTab::Sftp;
                        self.run_ssh(
                            SshRequest {
                                conn,
                                operation: SshOperation::Sftp(Side::Right),
                                origin: SshOrigin::List,
                            },
                            None,
                            window,
                            cx,
                        );
                    } else {
                        let focused = self.terminal_workspace.update(cx, |ws, cx| {
                            ws.focus_existing_session(Some(&id), window, cx)
                        });
                        if focused {
                            self.current_tab = MainTab::Terminal;
                        } else {
                            self.connect_in_new_tab(conn, window, cx);
                        }
                    }
                }
            }
            ConnectionAction::Files(id) => {
                if let Some(conn) = self.saved_ssh_connection(&id) {
                    self.open_terminal_files(conn, None, window, cx);
                }
            }
            ConnectionAction::CopyHost(id) => self.copy_endpoint(&id, false, window, cx),
            ConnectionAction::CopySsh(id) => self.copy_endpoint(&id, true, window, cx),
            ConnectionAction::Run(id, operation) => {
                if let Some(conn) = self.saved_connection(&id).cloned() {
                    let operation = if operation == SshOperation::Connect && is_ftp(&conn) {
                        if !self.sftp.can_choose_server(Side::Right) {
                            return;
                        }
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
            ConnectionAction::SetReconnect(value) => {
                if let Some(editor) = &mut self.connection_ui.editor {
                    editor.set_reconnect(value);
                }
            }
            ConnectionAction::SetLoginCommand(id) => {
                if let Some(editor) = &mut self.connection_ui.editor {
                    editor.login_command.select(id);
                    editor.feedback = None;
                }
            }
            ConnectionAction::SetJumpMode(mode) => {
                if let Some(editor) = &mut self.connection_ui.editor {
                    editor.jump_mode = mode;
                    editor.feedback = None;
                }
            }
            ConnectionAction::SetJumpHostId(jump_host_id) => {
                if let Some(editor) = &mut self.connection_ui.editor {
                    editor.jump_host_id = jump_host_id;
                    editor.jump_mode = JumpHostMode::Custom;
                    editor.feedback = None;
                }
            }
            ConnectionAction::SetGroupJumpHost(group, jump_host_id) => {
                let group = group.trim().to_owned();
                match self
                    .config_store
                    .set_group_jump_host(&group, jump_host_id.as_deref())
                {
                    Ok(group_jump_hosts) => {
                        self.config_info.state.group_jump_hosts = group_jump_hosts;
                        self.refresh_after_route_edit(cx);
                        self.config_info.loaded_from_disk = true;
                        self.config_info.warning = None;
                        if !group.is_empty()
                            && jump_host_id
                                .as_deref()
                                .is_some_and(|id| !id.trim().is_empty())
                            && !self
                                .config_info
                                .state
                                .connection_groups
                                .iter()
                                .any(|g| g.trim() == group)
                        {
                            self.config_info.state.connection_groups.push(group.clone());
                        }
                        let has_host = jump_host_id
                            .as_deref()
                            .is_some_and(|id| !id.trim().is_empty());
                        let label = jump_host_id
                            .as_deref()
                            .and_then(|id| self.saved_connection(id))
                            .map(|c| format!("{group} → {}", c.name))
                            .unwrap_or(group);
                        let action_label = if has_host {
                            "已设置分组默认跳板机"
                        } else {
                            "已清除分组默认跳板机"
                        };
                        self.report_connection_result(
                            true,
                            Message::Named(action_label, label),
                            false,
                            cx,
                        );
                    }
                    Err(err) => {
                        self.report_connection_result(
                            false,
                            Message::Failure("设置分组默认跳板机失败。", err.to_string()),
                            false,
                            cx,
                        );
                    }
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
            ConnectionAction::OpenNewGroup => self.open_group_editor(None, window, cx),
            ConnectionAction::OpenRenameGroup(old_name) => {
                let trimmed = old_name.trim().to_owned();
                if !trimmed.is_empty() {
                    self.open_group_editor(Some(trimmed), window, cx);
                }
            }
            ConnectionAction::SaveGroupDialog => self.save_group_dialog(window, cx),
            ConnectionAction::DeleteGroup(name) => {
                let name = name.trim().to_owned();
                if name.is_empty() {
                    return;
                }
                let connection_count = self
                    .config_info
                    .state
                    .connections
                    .iter()
                    .filter(|conn| group_name(conn) == name)
                    .count();
                let shared_forward_count = self
                    .config_info
                    .state
                    .port_forwards
                    .iter()
                    .filter(|rule| rule.is_shared() && rule.group.trim() == name)
                    .count();
                let jump_host_name = self
                    .config_info
                    .state
                    .group_jump_hosts
                    .get(&name)
                    .and_then(|id| self.saved_connection(id))
                    .map(|c| {
                        let trimmed = c.name.trim();
                        if trimmed.is_empty() {
                            c.host.clone()
                        } else {
                            trimmed.to_owned()
                        }
                    });
                self.show_connection_confirmation(
                    ConnectionConfirmation::DeleteGroup {
                        name,
                        connection_count,
                        shared_forward_count,
                        jump_host_name,
                    },
                    window,
                    cx,
                );
            }
            ConnectionAction::NewSharedForward(group) => {
                let fallback_conn = self.ssh_fallback_for_group(&group);
                let ws = self.terminal_workspace.clone();
                window.defer(cx, move |window, cx| {
                    ws.update(cx, |ws, cx| {
                        ws.open_shared_port_forward_modal(group, None, fallback_conn, window, cx);
                    });
                });
            }
            ConnectionAction::EditSharedForward(rule) => {
                let group = rule.group.trim().to_owned();
                let fallback_conn = self.ssh_fallback_for_group(&group);
                let ws = self.terminal_workspace.clone();
                window.defer(cx, move |window, cx| {
                    ws.update(cx, |ws, cx| {
                        ws.open_shared_port_forward_modal(
                            group,
                            Some(rule),
                            fallback_conn,
                            window,
                            cx,
                        );
                    });
                });
            }
            ConnectionAction::DeleteSharedForward(rule) => {
                self.show_connection_confirmation(
                    ConnectionConfirmation::DeleteSharedForward { rule },
                    window,
                    cx,
                );
            }
            ConnectionAction::Confirm => self.confirm_connection_action(window, cx),
            ConnectionAction::Cancel => {
                if let Some(confirmation) = self.connection_ui.confirmation.take() {
                    if let ConnectionConfirmation::HostKey { request, .. } = confirmation {
                        if request.operation == SshOperation::IdeFiles {
                            self.ide.pending_open = None;
                        }
                        self.report_ssh_result(&request, false, "已取消主机指纹确认".into(), cx);
                    }
                } else if self.connection_ui.transfer.is_some() {
                    self.connection_ui.transfer = None;
                } else if self.connection_ui.group_editor.is_some() {
                    self.connection_ui.group_editor = None;
                } else {
                    self.connection_ui.editor = None;
                }
                self.restore_connection_focus(window, cx);
            }
        }
        self.present_ssh_confirmation(window, cx);
        cx.notify();
    }

    pub(crate) fn saved_connection(&self, id: &str) -> Option<&Connection> {
        self.config_info
            .state
            .connections
            .iter()
            .find(|conn| conn.id == id)
    }

    pub(crate) fn is_production(&self, id: &str) -> bool {
        self.saved_connection(id)
            .is_some_and(|conn| conn.marks.production)
    }

    pub(crate) fn saved_ssh_connection(&self, id: &str) -> Option<Connection> {
        self.saved_connection(id)
            .filter(|conn| !conn.id.is_empty() && !is_ftp(conn))
            .cloned()
    }

    pub(crate) fn saved_ssh_connections(&self) -> Vec<Connection> {
        crate::views::connections::marks::ordered(&self.config_info.state.connections)
            .into_iter()
            .filter(|conn| !conn.id.is_empty() && !is_ftp(conn))
            .cloned()
            .collect()
    }

    pub(crate) fn resolved_ssh_route(
        &self,
        id: &str,
    ) -> Result<(Connection, Vec<Connection>, i32), CoreError> {
        let Some(conn) = self.saved_ssh_connection(id) else {
            return Err(CoreError::Validation(
                "找不到该转发规则对应的 SSH 连接配置。".into(),
            ));
        };
        let (resolved, hops) = self.config_store.resolve_ssh_route_with_secrets(conn)?;
        Ok((resolved, hops, self.config_info.state.settings.keepalive))
    }

    pub(crate) fn resolved_jump_tooltip(&self, id: &str) -> Option<String> {
        let conn = self.saved_ssh_connection(id)?;
        let chain = kun_core::resolve_jump_chain(
            &conn,
            &self.config_info.state.connections,
            &self.config_info.state.group_jump_hosts,
        )
        .ok()?;
        if chain.hops.is_empty() {
            return None;
        }
        let names: Vec<String> = chain
            .hops
            .iter()
            .map(|h| {
                let name = h.name.trim();
                if name.is_empty() {
                    h.host.clone()
                } else {
                    name.to_owned()
                }
            })
            .collect();
        if crate::i18n::english() {
            Some(format!("Via jump host: {}", names.join(" → ")))
        } else {
            Some(format!("经由跳板机：{}", names.join(" → ")))
        }
    }

    pub(crate) fn resolved_jump_connecting_notice(&self, conn: &Connection) -> Option<String> {
        let chain = kun_core::resolve_jump_chain(
            conn,
            &self.config_info.state.connections,
            &self.config_info.state.group_jump_hosts,
        )
        .ok()?;
        if chain.hops.is_empty() {
            return None;
        }
        let target_name = if conn.name.trim().is_empty() {
            format!("{}@{}", conn.username, conn.host)
        } else {
            conn.name.trim().to_owned()
        };
        let mut route: Vec<String> = chain
            .hops
            .iter()
            .map(|h| {
                let name = h.name.trim();
                if name.is_empty() {
                    h.host.clone()
                } else {
                    name.to_owned()
                }
            })
            .collect();
        route.push(target_name);
        if crate::i18n::english() {
            Some(format!("Connecting via jump chain: {}…", route.join(" → ")))
        } else {
            Some(format!("正在通过跳板链路建连：{}…", route.join(" → ")))
        }
    }

    pub(super) fn active_connection_ids(&self, cx: &App) -> Vec<String> {
        self.with_sftp_profiles(cx.global::<ConnectedProfiles>().ids.clone())
    }

    fn with_sftp_profiles(&self, mut ids: Vec<String>) -> Vec<String> {
        for side in [Side::Left, Side::Right] {
            if let Some(connection) = &self.sftp.pane(side).remote
                && !ids.contains(&connection.id)
            {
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

    pub(crate) fn split_terminal_from_picker(
        &mut self,
        connection_id: Option<&str>,
        direction: kun_layout::SplitDirection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.current_tab = MainTab::Terminal;
        let connection = match connection_id {
            Some(id) => {
                let Some(conn) = self.saved_ssh_connection(id) else {
                    return;
                };
                let jump_notice = self.resolved_jump_connecting_notice(&conn);
                Some((conn, jump_notice))
            }
            None => None,
        };
        self.terminal_workspace.update(cx, |ws, cx| {
            ws.split_pane_with_connection(None, direction, connection, window, cx);
        });
    }

    pub(crate) fn switch_pane_from_picker(
        &mut self,
        pane_id: &str,
        connection_id: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.current_tab = MainTab::Terminal;
        let connection = match connection_id {
            Some(id) => {
                let Some(conn) = self.saved_ssh_connection(id) else {
                    return;
                };
                let jump_notice = self.resolved_jump_connecting_notice(&conn);
                Some((conn, jump_notice))
            }
            None => None,
        };
        self.terminal_workspace.update(cx, |ws, cx| {
            ws.switch_pane_connection(pane_id, connection, window, cx);
        });
    }

    fn connect_in_new_tab(
        &mut self,
        conn: Connection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.current_tab = MainTab::Terminal;
        // The workspace cannot read this app entity during its GPUI update.
        let jump_notice = self.resolved_jump_connecting_notice(&conn);
        self.terminal_workspace.update(cx, |ws, cx| {
            ws.open_connecting_ssh(conn, jump_notice, window, cx)
        });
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
        let conn = self.saved_ssh_connection(connection_id);
        let jump_notice = conn
            .as_ref()
            .and_then(|conn| self.resolved_jump_connecting_notice(conn));
        let started = self.terminal_workspace.update(cx, |ws, cx| {
            ws.start_manual_reconnect(&pane_id, connection_id, jump_notice.as_deref(), cx)
        });
        if !started {
            return;
        }
        if let Some(conn) = conn {
            self.connect_ssh_pane(pane_id, conn, window, cx);
        } else {
            self.terminal_workspace.update(cx, |ws, cx| {
                ws.ssh_failed(&pane_id, tr("原连接配置已移除，无法重连"), cx)
            });
        }
    }

    pub(crate) fn duplicate_terminal(
        &mut self,
        connection_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.connection_ui.confirmation.is_some() {
            return;
        }
        if let Some(conn) = self.saved_ssh_connection(connection_id) {
            self.connect_in_new_tab(conn, window, cx);
        } else {
            use gpui_kit::component::WindowExt;
            window.push_notification(
                crate::views::controls::warning_notification(
                    tr("原连接配置已移除，无法复制终端。"),
                    cx,
                ),
                cx,
            );
        }
    }

    // Carry the path on this request so a host-key challenge or an error
    // cannot redirect a later, unrelated SFTP connection.
    pub(super) fn connect_terminal_sftp(
        &mut self,
        conn: Connection,
        side: Side,
        path: Option<RemotePath>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.run_ssh(
            SshRequest {
                conn,
                operation: SshOperation::Sftp(side),
                origin: path.map_or(SshOrigin::List, SshOrigin::SftpDirectory),
            },
            None,
            window,
            cx,
        );
    }

    pub(super) fn begin_ide_request(
        &mut self,
        id: &str,
        terminal: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.connection_ui.progress.is_some() || self.connection_ui.confirmation.is_some() {
            return;
        }
        self.ide.pending_open = None;
        if let Some(conn) = self
            .saved_connection(id)
            .filter(|conn| !is_ftp(conn))
            .cloned()
        {
            if terminal && !self.ide.matches_host(&conn) {
                self.ide
                    .feedback(false, "SSH 连接配置已移除或目标已更改，请重新连接。", cx);
                return;
            }
            let operation = if terminal {
                SshOperation::IdeTerminal
            } else {
                SshOperation::IdeFiles
            };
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

    pub(crate) fn all_connection_group_names(&self) -> Vec<String> {
        let mut groups = BTreeSet::new();
        for g in &self.config_info.state.connection_groups {
            let trimmed = g.trim();
            if !trimmed.is_empty() {
                groups.insert(trimmed.to_owned());
            }
        }
        for conn in &self.config_info.state.connections {
            let trimmed = conn.group.trim();
            if !trimmed.is_empty() {
                groups.insert(trimmed.to_owned());
            }
        }
        for rule in &self.config_info.state.port_forwards {
            if rule.is_shared() {
                let trimmed = rule.group.trim();
                if !trimmed.is_empty() {
                    groups.insert(trimmed.to_owned());
                }
            }
        }
        for g in self.config_info.state.group_jump_hosts.keys() {
            let trimmed = g.trim();
            if !trimmed.is_empty() {
                groups.insert(trimmed.to_owned());
            }
        }
        groups.into_iter().collect()
    }

    fn ssh_fallback_for_group(&self, group: &str) -> Connection {
        let target = group.trim();
        self.config_info
            .state
            .connections
            .iter()
            .find(|conn| !conn.id.is_empty() && !is_ftp(conn) && conn.group.trim() == target)
            .or_else(|| {
                self.config_info
                    .state
                    .connections
                    .iter()
                    .find(|conn| !conn.id.is_empty() && !is_ftp(conn))
            })
            .cloned()
            .unwrap_or_default()
    }

    fn open_connection_editor(
        &mut self,
        connection: Connection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.connection_ui.return_focus = window.focused(cx);
        // The terminal panel saves changes independently of the app's startup snapshot.
        let commands = self.config_store.load_readonly().state.commands;
        let editor = ConnectionEditor::new(connection, commands, window, cx);
        editor.focus(window, cx);
        self.connection_ui.editor = Some(editor);
    }

    fn open_group_editor(
        &mut self,
        renaming: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.connection_ui.return_focus = window.focused(cx);
        let editor = GroupEditor::new(renaming, window, cx);
        editor.focus(window, cx);
        self.connection_ui.group_editor = Some(editor);
    }

    fn save_group_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((renaming, raw_name, color)) =
            self.connection_ui.group_editor.as_ref().map(|editor| {
                (
                    editor.renaming.clone(),
                    editor.name.read(cx).value().trim().to_owned(),
                    editor.color,
                )
            })
        else {
            return;
        };
        if raw_name.is_empty() {
            if let Some(editor) = &mut self.connection_ui.group_editor {
                editor.error = Some(FormError::Validation("分组名称不能为空。".into()));
            }
            return;
        }
        match renaming {
            None => match self.config_store.add_connection_group(&raw_name) {
                Ok(groups) => {
                    group_color::save(None, &raw_name, color, window, cx);
                    self.config_info.state.connection_groups = groups;
                    self.config_info.loaded_from_disk = true;
                    self.config_info.warning = None;
                    self.connection_ui.group_editor = None;
                    self.connection_ui.filter = ConnectionFilter::Group(raw_name.clone());
                    self.restore_connection_focus(window, cx);
                    self.report_connection_result(
                        true,
                        Message::Named("已新建分组", raw_name),
                        false,
                        cx,
                    );
                }
                Err(err) => {
                    if let Some(editor) = &mut self.connection_ui.group_editor {
                        editor.error = Some(FormError::Operation(Timed::new(
                            err.to_string(),
                            cx,
                            |app| {
                                app.clear_group_editor_error();
                            },
                        )));
                    }
                }
            },
            Some(old_name) => {
                if old_name == raw_name {
                    group_color::save(None, &raw_name, color, window, cx);
                    self.connection_ui.group_editor = None;
                    self.restore_connection_focus(window, cx);
                    return;
                }
                match self
                    .config_store
                    .rename_connection_group(&old_name, &raw_name)
                {
                    Ok(result) => {
                        self.update_columns(
                            |columns, _| columns.rename_group(&old_name, &raw_name),
                            cx,
                        );
                        group_color::save(Some(&old_name), &raw_name, color, window, cx);
                        self.connection_ui.clear_selection();
                        self.connection_ui.undo_move = None;
                        self.config_info.state.connection_groups = result.groups;
                        self.config_info.state.connections = result.connections;
                        self.config_info.state.port_forwards = result.port_forwards.clone();
                        self.config_info.state.group_jump_hosts = result.group_jump_hosts;
                        Self::publish_route_change(cx);
                        self.config_info.loaded_from_disk = true;
                        self.config_info.warning = None;
                        self.terminal_workspace.update(cx, |ws, cx| {
                            ws.sync_port_forwards(result.port_forwards, &[], cx)
                        });
                        if matches!(
                            &self.connection_ui.filter,
                            ConnectionFilter::Group(active) if active == &old_name
                        ) {
                            self.connection_ui.filter = ConnectionFilter::Group(raw_name.clone());
                        }
                        self.connection_ui.group_editor = None;
                        self.restore_connection_focus(window, cx);
                        self.report_connection_result(
                            true,
                            Message::Named("已重命名分组", raw_name),
                            false,
                            cx,
                        );
                    }
                    Err(err) => {
                        if let Some(editor) = &mut self.connection_ui.group_editor {
                            editor.error = Some(FormError::Operation(Timed::new(
                                err.to_string(),
                                cx,
                                |app| {
                                    app.clear_group_editor_error();
                                },
                            )));
                        }
                    }
                }
            }
        }
    }

    fn show_connection_confirmation(
        &mut self,
        confirmation: ConnectionConfirmation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.connection_ui.editor.is_none() && self.connection_ui.group_editor.is_none() {
            self.connection_ui.return_focus = window.focused(cx);
        }
        self.connection_ui.confirmation = Some(confirmation);
        window.focus(&self.connection_ui.modal_focus, cx);
    }

    pub(super) fn present_ssh_confirmation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.quick_open.visible() || self.connection_ui.pending_host_keys.is_empty() {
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
        if let Some(group_editor) = &self.connection_ui.group_editor {
            group_editor.focus(window, cx);
        } else if let Some(editor) = &self.connection_ui.editor {
            editor.focus(window, cx);
        } else if let Some(focus) = self.connection_ui.return_focus.take() {
            window.focus(&focus, cx);
        } else {
            window.blur(cx);
        }
        self.focus_sftp_conflict(window, cx);
    }

    fn set_transfer_message(&mut self, success: bool, message: String, cx: &mut Context<Self>) {
        if let Some(transfer) = &mut self.connection_ui.transfer {
            transfer.message = Some(Feedback {
                success,
                message: message.into(),
            });
            cx.notify();
        }
    }

    fn import_connections_dialog(&mut self, cx: &mut Context<Self>) {
        let Some(raw) = self
            .connection_ui
            .transfer
            .as_ref()
            .map(|transfer| transfer.import_path.read(cx).value().trim().to_owned())
        else {
            return;
        };
        if raw.is_empty() {
            self.set_transfer_message(false, "请填写导入路径。".into(), cx);
            return;
        }
        let path = kun_core::config::transfer::expand_path(&raw);
        match kun_core::config::transfer::import_connections_from_path(&path)
            .and_then(|import| self.apply_connection_import(import, cx))
        {
            Ok(message) => self.set_transfer_message(true, message, cx),
            Err(err) => self.set_transfer_message(false, err.to_string(), cx),
        }
    }

    fn apply_connection_import(
        &mut self,
        import: kun_core::config::transfer::ConnectionImport,
        cx: &mut Context<Self>,
    ) -> Result<String, CoreError> {
        let key_of = |conn: &Connection| {
            (
                conn.host.trim().to_lowercase(),
                conn.port,
                conn.username.trim().to_lowercase(),
            )
        };
        let mut existing: HashMap<(String, i32, String), String> = self
            .config_info
            .state
            .connections
            .iter()
            .map(|conn| (key_of(conn), conn.id.clone()))
            .collect();
        let mut added = 0usize;
        let mut skipped = import.skipped;
        let mut failed = 0usize;
        let mut remap: HashMap<String, String> = HashMap::new();
        let mut pending: Vec<Connection> = Vec::new();
        let mut unresolved: HashSet<String> = HashSet::new();
        for conn in import.connections {
            let key = key_of(&conn);
            if let Some(existing_id) = existing.get(&key) {
                remap.insert(conn.id.clone(), existing_id.clone());
                skipped += 1;
            } else {
                unresolved.insert(conn.id.clone());
                pending.push(conn);
            }
        }
        // Jump targets may appear after their dependents and may themselves be
        // skipped as duplicates. Save in dependency order and remap to existing ids.
        loop {
            if pending.is_empty() {
                break;
            }
            let mut progressed = false;
            let mut deferred = Vec::new();
            for mut conn in pending {
                if conn.jump_mode == JumpHostMode::Custom && !conn.jump_host_id.is_empty() {
                    if let Some(mapped) = remap.get(&conn.jump_host_id) {
                        conn.jump_host_id = mapped.clone();
                    } else if unresolved.contains(&conn.jump_host_id) {
                        deferred.push(conn);
                        continue;
                    }
                }
                let original_id = conn.id.clone();
                let key = key_of(&conn);
                match self.config_store.save_connection(conn) {
                    Ok(saved) => {
                        remap.insert(original_id.clone(), saved.id.clone());
                        existing.insert(key, saved.id.clone());
                        unresolved.remove(&original_id);
                        self.config_info.state.connections.push(saved);
                        added += 1;
                        progressed = true;
                    }
                    Err(_) => {
                        unresolved.remove(&original_id);
                        failed += 1;
                        progressed = true;
                    }
                }
            }
            pending = deferred;
            if !pending.is_empty() && !progressed {
                failed += pending.len();
                break;
            }
        }
        for group in import.groups {
            let group = group.trim();
            if group.is_empty()
                || self
                    .config_info
                    .state
                    .connection_groups
                    .iter()
                    .any(|existing| existing.trim() == group)
            {
                continue;
            }
            if let Ok(groups) = self.config_store.add_connection_group(group) {
                self.config_info.state.connection_groups = groups;
            }
        }
        self.config_info.loaded_from_disk = true;
        self.config_info.warning = None;
        self.refresh_after_route_edit(cx);
        if added == 0 && failed == 0 {
            return Err(CoreError::Validation(if crate::i18n::english() {
                format!("No connections imported: {skipped} duplicate or invalid item(s) skipped.")
            } else {
                format!("没有导入连接：已跳过 {skipped} 个重复或无效项。")
            }));
        }
        let mut message = if crate::i18n::english() {
            format!("Imported {added} connection(s).")
        } else {
            format!("已导入 {added} 个连接。")
        };
        if skipped > 0 {
            message.push_str(&if crate::i18n::english() {
                format!(" Skipped {skipped} duplicate or invalid item(s).")
            } else {
                format!("跳过 {skipped} 个重复或无效项。")
            });
        }
        if failed > 0 {
            message.push_str(&if crate::i18n::english() {
                format!(" Failed to save {failed} connection(s).")
            } else {
                format!("{failed} 个连接保存失败。")
            });
        }
        Ok(message)
    }

    fn export_connections_dialog(&mut self, cx: &mut Context<Self>) {
        let Some(raw) = self
            .connection_ui
            .transfer
            .as_ref()
            .map(|transfer| transfer.export_path.read(cx).value().trim().to_owned())
        else {
            return;
        };
        if raw.is_empty() {
            self.set_transfer_message(false, "请填写导出文件路径。".into(), cx);
            return;
        }
        let path = kun_core::config::transfer::expand_path(&raw);
        let result = kun_core::config::transfer::export_connections_to_path(
            &path,
            &self.config_info.state.connections,
            &self.config_info.state.connection_groups,
        );
        match result {
            Ok(count) => {
                let message = if crate::i18n::english() {
                    format!("Exported {count} connection(s) to {}.", path.display())
                } else {
                    format!("已导出 {count} 个连接到 {}。", path.display())
                };
                self.set_transfer_message(true, message, cx);
            }
            Err(err) => self.set_transfer_message(false, err.to_string(), cx),
        }
    }

    fn save_connection(&mut self, conn: Connection, window: &mut Window, cx: &mut Context<Self>) {
        let saved = match self.config_store.save_connection(conn) {
            Ok(saved) => saved,
            Err(err) => {
                self.report_connection_result(
                    false,
                    Message::Failure("保存失败。", err.to_string()),
                    true,
                    cx,
                );
                return;
            }
        };
        let message = Message::Named("已保存", saved.name.clone());
        cx.set_global(RetryOverrideChanged(saved.id.clone(), saved.auto_reconnect));
        cx.set_global(MarksChanged {
            id: saved.id.clone(),
            marks: saved.marks,
        });
        let connections = &mut self.config_info.state.connections;
        if let Some(slot) = connections.iter_mut().find(|conn| conn.id == saved.id) {
            *slot = saved;
        } else {
            connections.push(saved);
        }
        self.config_info.loaded_from_disk = true;
        self.config_info.warning = None;
        self.connection_ui.editor = None;
        self.connection_ui.undo_move = None;
        self.refresh_after_route_edit(cx);
        self.reset_missing_connection_group();
        self.restore_connection_focus(window, cx);
        self.report_connection_result(true, message, false, cx);
    }

    fn reset_missing_connection_group(&mut self) {
        if let ConnectionFilter::Group(group) = &self.connection_ui.filter {
            let exists = self
                .config_info
                .state
                .connection_groups
                .iter()
                .any(|g| g.trim() == group)
                || self
                    .config_info
                    .state
                    .connections
                    .iter()
                    .any(|conn| group_name(conn) == group)
                || self
                    .config_info
                    .state
                    .port_forwards
                    .iter()
                    .any(|rule| rule.is_shared() && rule.group.trim() == group)
                || self
                    .config_info
                    .state
                    .group_jump_hosts
                    .contains_key(group.as_str());
            if !exists {
                self.connection_ui.filter = ConnectionFilter::All;
            }
        }
    }

    fn confirm_connection_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(confirmation) = self.connection_ui.confirmation.take() else {
            return;
        };
        self.restore_connection_focus(window, cx);
        match confirmation {
            ConnectionConfirmation::HostKey { request, conflict } => {
                self.run_ssh(
                    *request,
                    Some((conflict.hop_index, conflict.fingerprint)),
                    window,
                    cx,
                );
            }
            ConnectionConfirmation::Delete { connection, .. } => {
                let id = connection.id;
                match self.config_store.delete_connection(&id) {
                    Ok(result) => {
                        self.connection_ui.clear_selection();
                        self.connection_ui.undo_move = None;
                        self.config_info.state.connection_groups = result.groups;
                        self.config_info.state.connections = result.connections;
                        self.config_info.state.port_forwards = result.port_forwards;
                        self.config_info.state.group_jump_hosts = result.group_jump_hosts;
                        Self::publish_route_change(cx);
                        self.config_info.loaded_from_disk = true;
                        self.config_info.warning = None;
                        cx.set_global(DisconnectedProfile(id.clone()));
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
                    Err(err) => self.report_connection_result(
                        false,
                        Message::Failure("删除失败。", err.to_string()),
                        false,
                        cx,
                    ),
                }
            }
            ConnectionConfirmation::DeleteGroup { name, .. } => {
                let removed_ids: Vec<String> = self
                    .config_info
                    .state
                    .port_forwards
                    .iter()
                    .filter(|rule| rule.is_shared() && rule.group.trim() == name)
                    .map(|rule| rule.id.clone())
                    .collect();
                match self.config_store.delete_connection_group(&name) {
                    Ok(result) => {
                        self.update_columns(|columns, _| columns.remove_group(&name), cx);
                        group_color::save(None, &name, Some(Default::default()), window, cx);
                        self.connection_ui.clear_selection();
                        self.connection_ui.undo_move = None;
                        self.config_info.state.connection_groups = result.groups;
                        self.config_info.state.connections = result.connections;
                        self.config_info.state.port_forwards = result.port_forwards.clone();
                        self.config_info.state.group_jump_hosts = result.group_jump_hosts;
                        Self::publish_route_change(cx);
                        self.config_info.loaded_from_disk = true;
                        self.config_info.warning = None;
                        self.terminal_workspace.update(cx, |ws, cx| {
                            ws.sync_port_forwards(result.port_forwards, &removed_ids, cx);
                        });
                        if matches!(
                            &self.connection_ui.filter,
                            ConnectionFilter::Group(active) if active == &name
                        ) {
                            self.connection_ui.filter = ConnectionFilter::All;
                        }
                        self.report_connection_result(
                            true,
                            Message::Named("已删除分组", name),
                            false,
                            cx,
                        );
                    }
                    Err(err) => {
                        self.report_connection_result(
                            false,
                            Message::Failure("删除失败。", err.to_string()),
                            false,
                            cx,
                        );
                    }
                }
            }
            ConnectionConfirmation::DeleteSharedForward { rule } => {
                let rule_id = rule.id.clone();
                match self
                    .config_store
                    .update_port_forwards(|list| list.retain(|item| item.id != rule_id))
                {
                    Ok(rules) => {
                        self.config_info.state.port_forwards = rules.clone();
                        self.config_info.loaded_from_disk = true;
                        self.config_info.warning = None;
                        let removed = [rule_id];
                        self.terminal_workspace.update(cx, |ws, cx| {
                            ws.sync_port_forwards(rules, &removed, cx);
                        });
                        self.report_connection_result(
                            true,
                            Message::Named("已删除共享转发", rule.name),
                            false,
                            cx,
                        );
                    }
                    Err(err) => {
                        self.report_connection_result(
                            false,
                            Message::Failure("删除失败。", err.to_string()),
                            false,
                            cx,
                        );
                    }
                }
            }
        }
    }

    fn run_ssh(
        &mut self,
        request: SshRequest,
        accept_host: Option<(Option<usize>, String)>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let retry = match &request.origin {
            SshOrigin::Terminal(id) => self.terminal_workspace.read(cx).retry_token(id),
            _ => None,
        };
        let progress = match (accept_host.is_some(), request.operation) {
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
            // Background tabs created by a batch have no viewport yet.
            // Their first layout will resize the remote PTY to the real grid.
            workspace.pane_size(pane_id, cx).unwrap_or((100, 30))
        } else {
            self.connection_ui.progress = Some(progress);
            // The embedded IDE terminal is created after its SSH connection.
            (100, 30)
        };
        if matches!(
            request.operation,
            SshOperation::IdeFiles | SshOperation::IdeTerminal
        ) {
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
        let progress_cb: Option<kun_core::HopProgressCallback> = if let SshOrigin::Terminal(pane_id) =
            &request.origin
            && request.operation == SshOperation::Connect
        {
            let (tx, rx) = async_channel::unbounded::<JumpConnectStage>();
            let ws = self.terminal_workspace.downgrade();
            let pane = pane_id.clone();
            let cb: kun_core::HopProgressCallback = Arc::new(move |stage| {
                let _ = tx.send_blocking(stage);
            });
            cx.spawn(async move |_, cx| {
                while let Ok(stage) = rx.recv().await {
                    let msg = if crate::i18n::english() {
                        if stage.total <= 1 {
                            format!("Connecting to {} ({})…", stage.node_name, stage.endpoint)
                        } else if stage.is_target {
                            format!(
                                "Connecting to target {} ({}/{})…",
                                stage.node_name, stage.step, stage.total
                            )
                        } else {
                            format!(
                                "Connecting via jump host {} ({}/{})…",
                                stage.node_name, stage.step, stage.total
                            )
                        }
                    } else if stage.total <= 1 {
                        format!("正在连接 {} ({})…", stage.node_name, stage.endpoint)
                    } else if stage.is_target {
                        format!(
                            "正在连接目标主机 {} ({}/{})…",
                            stage.node_name, stage.step, stage.total
                        )
                    } else {
                        format!(
                            "正在连接跳板机 {} ({}/{})…",
                            stage.node_name, stage.step, stage.total
                        )
                    };
                    if ws
                        .update(cx, |ws, cx| ws.ssh_connecting_notice(&pane, &msg, cx))
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .detach();
            Some(cb)
        } else {
            None
        };
        let store = self.config_store.clone();
        let backend = Arc::clone(&self.backend);
        let worker_backend = Arc::clone(&backend);
        let keepalive = self.config_info.state.settings.keepalive;

        // Only unmeasured background tabs need queuing. Normal connections
        // and reconnects retain their original scheduling.
        let batch = match &request.origin {
            SshOrigin::Terminal(id)
                if retry.is_none()
                    && self.terminal_workspace.read(cx).pane_size(id, cx).is_none() =>
            {
                Some((id.clone(), self.connection_ui.batch_slots.clone()))
            }
            _ => None,
        };
        let queued = batch.is_some();
        let work = async move {
            let outcome = (|| {
                let (conn, hops, keepalive) = if matches!(
                    request.operation,
                    SshOperation::Connect | SshOperation::IdeTerminal
                ) {
                    let route = store.saved_ssh_route(&request.conn, retry.is_some())?;
                    if queued
                        && (route.target.login_command_id != request.conn.login_command_id
                            || route.target.group != request.conn.group
                            || route.target.jump_mode != request.conn.jump_mode
                            || route.target.jump_host_id != request.conn.jump_host_id)
                    {
                        return Err(CoreError::Validation("SSH 连接或自动重连设置已更改".into()));
                    }
                    (route.target, route.hops, route.keepalive)
                } else if is_ftp(&request.conn) {
                    (
                        store.resolve_connection_with_secrets(request.conn.clone()),
                        Vec::new(),
                        keepalive,
                    )
                } else {
                    let (target, hops) =
                        store.resolve_ssh_route_with_secrets(request.conn.clone())?;
                    (target, hops, keepalive)
                };
                if let Some((hop_index, fingerprint)) = accept_host {
                    worker_backend.accept_known_host_with_hops(
                        &conn,
                        &hops,
                        hop_index,
                        &fingerprint,
                    )?;
                }
                match request.operation {
                    SshOperation::Test if is_ftp(&conn) => {
                        let started = std::time::Instant::now();
                        FtpConnection::connect(&conn)?;
                        Ok(SshOutcome::Tested(ConnectionTestResult {
                            ok: true,
                            message: "FTP 登录成功".into(),
                            protocol: "ftp".into(),
                            latency: format!("{} ms", started.elapsed().as_millis()),
                        }))
                    }
                    SshOperation::Test => worker_backend
                        .test_connection_with_hops(&conn, &hops)
                        .map(SshOutcome::Tested),
                    SshOperation::Connect | SshOperation::IdeTerminal => worker_backend
                        .create_ssh_session_with_hops(
                            &conn,
                            &hops,
                            keepalive,
                            cols,
                            rows,
                            progress_cb,
                        )
                        .map(|session| {
                            // Resolve on the worker after host verification. A missing
                            // command/key must never break a successful SSH login.
                            let login = store.read_login_command_with_secrets(&conn);
                            SshOutcome::Connected(session, login)
                        }),
                    SshOperation::IdeFiles => {
                        let client = worker_backend.open_sftp_with_hops(&conn, &hops, keepalive)?;
                        let directory = client.list(&RemotePath::from("."))?;
                        Ok(SshOutcome::IdeFiles(client, directory))
                    }
                    SshOperation::Sftp(side) => {
                        let (client, home) = if is_ftp(&conn) {
                            let (client, home) = FtpConnection::connect(&conn)?;
                            (RemoteClient::Ftp(client), home)
                        } else {
                            (
                                RemoteClient::Sftp(
                                    worker_backend.open_sftp_with_hops(&conn, &hops, keepalive)?,
                                ),
                                RemotePath::from("."),
                            )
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
        };

        cx.spawn_in(window, async move |this, cx| {
            let permit = if let Some((id, slots)) = batch {
                let Ok(permit) = slots.acquire_owned().await else {
                    return;
                };
                if !this
                    .read_with(cx, |app, cx| {
                        app.terminal_workspace.read(cx).is_connecting(&id, cx)
                    })
                    .unwrap_or(false)
                {
                    return;
                }
                Some(permit)
            } else {
                None
            };
            let (request, outcome) = cx.background_executor().spawn(work).await;
            drop(permit);
            let session_id = match &outcome {
                Ok(SshOutcome::Connected((info, _, _), _)) => Some(info.id.clone()),
                _ => None,
            };
            if this
                .update_in(cx, |this, window, cx| {
                    this.finish_ssh(request, outcome, retry, window, cx)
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
        retry: Option<uuid::Uuid>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let SshOrigin::Terminal(pane_id) = &request.origin {
            let ws = self.terminal_workspace.read(cx);
            if !ws.is_connecting(pane_id, cx) || ws.retry_token(pane_id) != retry {
                if let Ok(SshOutcome::Connected((info, _, _), _)) = outcome {
                    let _ = self.backend.close_session(&info.id);
                    ConnectedProfiles::refresh(cx);
                }
                return;
            }
            if retry.is_some()
                && let Err(error) = &outcome
            {
                record_failure(error, request.operation, true);
                self.terminal_workspace
                    .update(cx, |ws, cx| ws.retry_failed(pane_id, error, cx));
                return;
            }
        } else {
            self.connection_ui.progress = None;
        }
        if matches!(
            request.operation,
            SshOperation::IdeFiles | SshOperation::IdeTerminal
        ) {
            self.ide.busy = false;
        }
        if let SshOperation::Sftp(side) = request.operation {
            self.sftp.pane_mut(side).connecting = false;
        }
        if let Err(error) = &outcome {
            record_failure(error, request.operation, false);
        }
        match outcome {
            Ok(SshOutcome::Tested(result)) => {
                let message = Message::Test(result.message, result.latency);
                self.report_ssh_result(&request, result.ok, message, cx);
            }
            Ok(SshOutcome::Connected((mut info, transport, rx), login)) => {
                if info.ssh_port == 0 {
                    info.ssh_port = u16::try_from(request.conn.port).unwrap_or_default();
                }
                if request.operation == SshOperation::IdeTerminal {
                    let session = info.id.clone();
                    self.set_ide_terminal(info, transport, rx, login, window, cx);
                    if self
                        .ide
                        .terminal
                        .as_ref()
                        .is_some_and(|pane| pane.read(cx).session_id == session)
                    {
                        self.record_connection_time(&request.conn.id, cx);
                    }
                } else if let SshOrigin::Terminal(pane_id) = &request.origin {
                    let route = self
                        .config_store
                        .saved_ssh_route(&request.conn, retry.is_some());
                    if retry.is_some() && route.is_err() {
                        let _ = self.backend.close_session(&info.id);
                        self.terminal_workspace
                            .update(cx, |ws, cx| ws.cancel_retry(pane_id, cx));
                        ConnectedProfiles::refresh(cx);
                        return;
                    }
                    let session_id = info.id.clone();
                    let connected = self.terminal_workspace.update(cx, |ws, cx| {
                        ws.attach_pane(pane_id, (info, transport, rx), login, cx)
                    });
                    if connected {
                        if retry.is_some() {
                            crate::diagnostics::record(crate::diagnostics::Kind::Recovered);
                        }
                        let conn_id = request.conn.id.clone();
                        self.record_connection_time(&conn_id, cx);
                        if let Ok(route) = route {
                            self.update_port_forwards_cache(route.port_forwards.clone());
                            self.terminal_workspace.update(cx, |ws, cx| {
                                ws.set_port_forwards(route.port_forwards);
                                ws.auto_start_port_forwards(
                                    route.target,
                                    route.hops,
                                    route.keepalive,
                                    window,
                                    cx,
                                );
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
                self.set_ide_connection(request.conn, client, directory, window, cx);
            }
            Ok(SshOutcome::Sftp(side, client, home, directory)) => {
                self.record_connection_time(&request.conn.id, cx);
                self.set_sftp_connection(side, request.conn, client, home, directory, window, cx);
                if let SshOrigin::SftpDirectory(path) = request.origin {
                    self.browse_terminal_directory(side, path, window, cx);
                }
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
                if request.operation == SshOperation::IdeFiles {
                    self.ide.pending_open = None;
                }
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
            .strftime("%Y-%m-%d %H:%M:%S%.3f")
            .to_string();
        if let Err(err) = self.config_store.touch_connection(id, &time) {
            self.notify_warning(
                Message::Failure("写入最近连接时间失败。", err.to_string()).text(),
                cx,
            );
        }
        if let Some(conn) = self
            .config_info
            .state
            .connections
            .iter_mut()
            .find(|conn| conn.id == id)
        {
            conn.last_connected.clone_from(&time);
            cx.set_global(LastConnected {
                id: id.to_owned(),
                stamp: time,
            });
        }
    }

    fn report_ssh_result(
        &mut self,
        request: &SshRequest,
        success: bool,
        message: Message,
        cx: &mut Context<Self>,
    ) {
        if matches!(
            request.operation,
            SshOperation::IdeFiles | SshOperation::IdeTerminal
        ) {
            self.ide.feedback(success, message, cx);
        } else if let SshOperation::Sftp(side) = request.operation {
            self.report_endpoint_result(side, success, message, cx);
        } else if let SshOrigin::Terminal(pane_id) = &request.origin {
            let text = message.text();
            self.terminal_workspace.update(cx, |ws, cx| {
                ws.ssh_failed(pane_id, &text, cx);
            });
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
        let feedback = Feedback { success, message };
        if in_editor && let Some(editor) = &mut self.connection_ui.editor {
            editor.feedback = Some(Timed::new(feedback, cx, |app| {
                if let Some(editor) = &mut app.connection_ui.editor {
                    editor.feedback = None;
                }
            }));
        } else {
            self.connection_ui.feedback = Some(Timed::new(feedback, cx, |app| {
                app.connection_ui.feedback = None;
            }));
        }
    }
}

fn record_failure(error: &CoreError, op: SshOperation, retry: bool) {
    use crate::diagnostics::{Kind, record};
    record(match error {
        CoreError::Auth(_) => Kind::Authentication,
        CoreError::Internal(detail) if detail.starts_with("authentication failed:") => {
            Kind::Authentication
        }
        CoreError::HostKeyConflict(_) => Kind::Fingerprint,
        _ if retry => Kind::RetryFailed,
        _ if matches!(op, SshOperation::Sftp(_) | SshOperation::IdeFiles) => {
            Kind::FileConnectionError
        }
        _ => Kind::ConnectionError,
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::ai_settings::AiProviders;
    use crate::persistence::DesktopRuntime;
    use gpui_kit::{TestAppContext, base::Root, test::TestWindowExt};
    use kun_core::ConfigStore;

    #[gpui_kit::test]
    fn disconnecting_in_another_window_cancels_a_pending_retry(cx: &mut TestAppContext) {
        use kun_terminal::{PtyError, PtyEvent, TerminalTransport, exit};

        struct MockTransport;
        impl TerminalTransport for MockTransport {
            fn write(&self, _: &[u8]) -> Result<(), PtyError> {
                Ok(())
            }
            fn resize(&self, _: u16, _: u16) -> Result<(), PtyError> {
                Ok(())
            }
            fn close(&self) {}
        }
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("config.json"));
        let profile = store
            .save_connection(Connection {
                id: "remote".into(),
                name: "Test".into(),
                username: "user".into(),
                host: "test.invalid".into(),
                auto_reconnect: Some(true),
                ..Default::default()
            })
            .unwrap();
        cx.update(|cx| {
            cx.set_global(DesktopRuntime::with_config(store));
            cx.set_global(AiProviders::default());
            gpui_kit::init(cx);
        });
        let first = cx
            .add_empty_window()
            .update(|window, cx| cx.new(|cx| KunTerminalApp::new(None, None, window, cx)));
        let (sender, rx) = async_channel::unbounded();
        let mut fixture = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let app = cx.new(|cx| KunTerminalApp::new(None, None, window, cx));
            let workspace = app.read(cx).terminal_workspace.clone();
            let id = workspace.update(cx, |ws, cx| {
                ws.open_connecting_ssh(profile, None, window, cx);
                let id = ws.active_pane_id().unwrap().to_owned();
                let info = kun_proto::SessionInfo {
                    id: "old".into(),
                    mode: "ssh".into(),
                    connection_id: "remote".into(),
                    host: "test.invalid".into(),
                    username: "user".into(),
                    ssh_port: 22,
                    ..Default::default()
                };
                assert!(ws.attach_pane(&id, (info, Arc::new(MockTransport), rx), Ok(None), cx));
                id
            });
            fixture = Some((workspace, id));
            Root::new(app, window, cx)
        });
        let (workspace, id) = fixture.unwrap();
        let button = gpui_kit::SharedString::from(format!("retry-cancel-{id}"));
        cx.update(|window, app| window.render_frame(app));
        sender
            .try_send(PtyEvent::Exit(exit::KEEPALIVE_TIMEOUT.into()))
            .unwrap();
        cx.run_until_parked();
        cx.update(|window, app| {
            window.render_frame(app);
            assert_eq!(window.find_all(button.clone()).len(), 1);
            first.update(app, |first, cx| {
                first.handle_connection_action(
                    ConnectionAction::Disconnect("remote".into()),
                    window,
                    cx,
                );
            });
        });
        cx.run_until_parked();
        cx.update(|window, app| {
            window.render_frame(app);
            assert!(window.find_all(button).is_empty());
            assert!(!workspace.read(app).is_connecting(&id, app));
        });
    }

    #[gpui_kit::test]
    fn marks_reorder_and_filter_rows_and_editor_saves_production(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("config.json"));
        for id in ["alpha", "beta"] {
            store
                .save_connection(Connection {
                    id: id.into(),
                    name: id.into(),
                    host: format!("{id}.invalid"),
                    username: "user".into(),
                    ..Default::default()
                })
                .unwrap();
        }
        cx.update(|cx| {
            cx.set_global(DesktopRuntime::with_config(store.clone()));
            cx.set_global(AiProviders::default());
            gpui_kit::init(cx);
        });
        let mut app = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| {
                let mut view = KunTerminalApp::new(None, None, window, cx);
                view.current_tab = MainTab::Connections;
                view
            });
            cx.set_reduce_motion(true);
            app = Some(view.clone());
            Root::new(view, window, cx)
        });
        let app = app.unwrap();
        cx.simulate_resize(gpui_kit::size(gpui_kit::px(1280.), gpui_kit::px(860.)));
        cx.update(|window, cx| {
            window.render_frame(cx);
            assert!(window.find_all("connection-pinned-beta").is_empty());
            assert!(window.find_all("connection-favorite-beta").is_empty());
            window.click("connection-select-beta", cx);
            window.render_frame(cx);
            window.click("connections-batch-pin", cx);
        });
        cx.update(|window, cx| {
            window.render_frame(cx);
            assert!(
                window.find("connection-open-beta").bounds().top()
                    < window.find("connection-open-alpha").bounds().top()
            );
            window.click("connections-batch-favorite", cx);
        });
        cx.update(|window, cx| {
            window.render_frame(cx);
            window.click("connection-nav-favorites", cx);
            window.render_frame(cx);
            assert!(window.find_all("connection-open-alpha").is_empty());
            assert_eq!(window.find_all("connection-open-beta").len(), 1);
            window.click("edit", cx);
            window.render_frame(cx);
            window.click("editor-production", cx);
            window.click("connection-save", cx);
        });
        cx.update(|window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find_all("prod-row-beta").len(), 1);
            app.update(cx, |app, cx| {
                app.run_batch(
                    vec!["beta".into()],
                    BatchAction::Mark(Mark::Production, false),
                    window,
                    cx,
                );
            });
        });
        cx.update(|window, cx| {
            window.render_frame(cx);
            assert!(window.find_all("prod-row-beta").is_empty());
            window.click("connection-select-beta", cx);
            window.render_frame(cx);
            window.click("connections-batch-favorite", cx);
        });
        cx.update(|window, cx| {
            window.render_frame(cx);
            assert!(window.find_all("connection-open-beta").is_empty());
        });
        let saved = store.load_readonly().state.connections;
        assert_eq!(saved[0].id, "alpha");
        assert_eq!(saved[0].marks, ConnectionMarks::default());
        assert_eq!(
            saved[1].marks,
            ConnectionMarks {
                pinned: true,
                ..Default::default()
            }
        );
    }

    #[gpui_kit::test]
    fn login_command_picker_reads_new_commands_and_clears_on_host_change(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("config.json"));
        let profile = store
            .save_connection(Connection {
                name: "Server".into(),
                host: "server.invalid".into(),
                username: "user".into(),
                ..Default::default()
            })
            .unwrap();
        cx.update(|cx| {
            cx.set_global(DesktopRuntime::with_config(store.clone()));
            cx.set_global(AiProviders::default());
            gpui_kit::init(cx);
        });
        let mut app = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| {
                let mut view = KunTerminalApp::new(None, None, window, cx);
                view.current_tab = MainTab::Connections;
                view
            });
            app = Some(view.clone());
            Root::new(view, window, cx)
        });
        let app = app.unwrap();
        store
            .update_commands(|state| {
                state.commands.push(CustomCommand {
                    id: "after-start".into(),
                    title: "Current user".into(),
                    command: "whoami".into(),
                    ..Default::default()
                });
            })
            .unwrap();
        let edit = |window: &mut Window, cx: &mut App| {
            app.update(cx, |app, cx| {
                app.handle_connection_action(
                    ConnectionAction::Edit(profile.id.clone()),
                    window,
                    cx,
                );
            });
            window.render_frame(cx);
        };
        cx.update(|window, cx| {
            edit(window, cx);
            window.click("connection-login-command", cx);
            window.render_frame(cx);
            assert_eq!(window.find_all("popup-menu").len(), 1);
            window.press("up", cx);
            window.press("enter", cx);
            window.render_frame(cx);
            window.click("connection-save", cx);
        });
        assert_eq!(
            store.load_readonly().state.connections[0].login_command_id,
            "after-start"
        );
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                let duplicate = ConnectionAction::Duplicate(profile.id.clone());
                app.handle_connection_action(duplicate, window, cx);
                let editor = app.connection_ui.editor.as_ref().unwrap();
                assert!(editor.connection(cx).unwrap().login_command_id.is_empty());
                app.handle_connection_action(ConnectionAction::Cancel, window, cx);
            });
            edit(window, cx);
            let editor = app.read(cx).connection_ui.editor.as_ref().unwrap();
            assert_eq!(
                editor.connection(cx).unwrap().login_command_id,
                "after-start"
            );
            window.press("tab", cx);
            window.input("new-", cx);
        });
        cx.update(|window, cx| {
            window.render_frame(cx);
            window.click("connection-save", cx);
        });
        let changed = &store.load_readonly().state.connections[0];
        assert_ne!(changed.host, profile.host);
        assert!(changed.login_command_id.is_empty());
    }
}
