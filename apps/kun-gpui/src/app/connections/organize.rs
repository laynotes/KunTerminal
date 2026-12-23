//! Actions on the visible connection list. Carry stable IDs across popups,
//! and check the configuration again at commit time.
mod moves;
#[cfg(test)]
mod tests;

use super::*;
use crate::app::mcp::{policy_hint, policy_label};
use crate::i18n::english;
use crate::persistence::DesktopRuntime;
use crate::views::connections::{columns::Columns, visible_connections};
use crate::views::controls::{notice_notification, warning_notification};
use gpui_kit::component::WindowExt;
use gpui_kit::{ClickEvent, ClipboardItem, KeyDownEvent, Modifiers, PromptLevel};
use kun_core::ConnectionChange;
use kun_proto::{LegacyConfigState, McpPolicy};
use std::time::Duration;

#[derive(Clone)]
pub(crate) enum BatchAction {
    Connect,
    Move(String),
    Mark(Mark, bool),
    Jump(JumpHostMode, String),
    Login(String),
    Reconnect(Option<bool>),
    Mcp(McpAccess),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum McpAccess {
    Deny,
    Inherit,
    Mode(McpPolicy),
}

impl McpAccess {
    pub(crate) fn from_connection(conn: &Connection) -> Self {
        if conn.mcp_allowed {
            conn.mcp_policy.map_or(Self::Inherit, Self::Mode)
        } else {
            Self::Deny
        }
    }

    pub(crate) fn label(self, global: McpPolicy) -> String {
        match self {
            Self::Deny => t("禁止", "Deny").into(),
            Self::Inherit => {
                let mode = policy_label(global);
                if english() {
                    format!("Use default ({mode})")
                } else {
                    format!("跟随全局（{mode}）")
                }
            }
            Self::Mode(mode) => policy_label(mode).into(),
        }
    }
}

struct ColumnsChanged;
impl gpui_kit::Global for ColumnsChanged {}

struct ListChanged(gpui_kit::EntityId);
impl gpui_kit::Global for ListChanged {}

pub(super) fn observe_changes(cx: &mut Context<KunTerminalApp>) {
    cx.observe_global::<ColumnsChanged>(|app, cx| {
        let columns = cx.global::<DesktopRuntime>().columns();
        if app.connection_ui.columns != columns {
            app.connection_ui.apply_columns(columns);
            cx.notify();
        }
    })
    .detach();
    cx.observe_global::<ListChanged>(|app, cx| {
        if cx.global::<ListChanged>().0 != cx.entity_id() {
            app.refresh_list(cx);
        }
    })
    .detach();
}

impl ConnectionUi {
    fn apply_columns(&mut self, columns: Columns) {
        if self.columns.order_changed(&columns, &self.filter) {
            self.drag.rows.set_offset(Default::default());
        }
        self.columns = columns;
    }

    pub(crate) fn clear_selection(&mut self) {
        self.selected.clear();
        self.selection_anchor = None;
    }

    fn select(&mut self, id: &str, order: &[String], toggle: bool, range: bool) {
        let Some(index) = order.iter().position(|item| item == id) else {
            return;
        };
        if range
            && let Some(anchor) = self
                .selection_anchor
                .as_ref()
                .and_then(|id| order.iter().position(|item| item == id))
        {
            if !toggle {
                self.selected.clear();
            }
            self.selected
                .extend(order[index.min(anchor)..=index.max(anchor)].iter().cloned());
        } else {
            if !toggle {
                self.selected.clear();
            }
            if !self.selected.remove(id) {
                self.selected.insert(id.to_owned());
            }
            self.selection_anchor = Some(id.into());
        }
    }
}

impl KunTerminalApp {
    pub(crate) fn update_columns(
        &mut self,
        edit: impl FnOnce(&mut Columns, &ConnectionFilter),
        cx: &mut Context<Self>,
    ) {
        // Always edit the latest shared layout, even before another window's
        // change notification arrives. Keep the active filter window-local.
        let mut columns = cx.global::<DesktopRuntime>().columns();
        edit(&mut columns, &self.connection_ui.filter);
        self.connection_ui.apply_columns(columns.clone());
        cx.notify();
        if !cx.global_mut::<DesktopRuntime>().record_columns(columns) {
            return;
        }
        cx.set_global(ColumnsChanged);
        self.connection_ui.column_save = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(350))
                .await;
            let _ = this.update(cx, |app, cx| {
                if let Err(err) = cx.global_mut::<DesktopRuntime>().flush() {
                    app.push_log(
                        "warning",
                        Message::Failure("保存窗口布局失败。", err.to_string()),
                        cx,
                    );
                }
            });
        }));
    }

    pub(crate) fn visible_connection_ids(&self, cx: &App) -> Vec<String> {
        let state = &self.config_info.state;
        let query = self
            .connection_ui
            .search
            .read(cx)
            .value()
            .trim()
            .to_lowercase();
        visible_connections(
            &state.connections,
            &state.group_jump_hosts,
            &self.active_connection_ids(cx),
            &self.connection_ui,
            &query,
        )
        .into_iter()
        .map(|conn| conn.id.clone())
        .collect()
    }

    pub(crate) fn clear_connection_selection(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.connection_ui.clear_selection();
        window.focus(&self.connection_ui.table_focus, cx);
        cx.notify();
    }

    pub(crate) fn select_all_visible_connections(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ids = self.visible_connection_ids(cx);
        self.connection_ui.selection_anchor = ids.first().cloned();
        self.connection_ui.selected = ids.into_iter().collect();
        window.focus(&self.connection_ui.table_focus, cx);
        cx.notify();
    }

    pub(crate) fn connection_list_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = &event.keystroke;
        let select_all = if cfg!(target_os = "macos") {
            Modifiers::command()
        } else {
            Modifiers::control()
        };
        if key.key == "a" && key.modifiers == select_all {
            self.select_all_visible_connections(window, cx);
        } else if key.key == "escape"
            && !key.modifiers.modified()
            && !self.connection_ui.selected.is_empty()
        {
            self.clear_connection_selection(window, cx);
        } else {
            return;
        }
        window.prevent_default();
        cx.stop_propagation();
    }

    pub(crate) fn click_connection(
        &mut self,
        id: &str,
        event: &ClickEvent,
        busy: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mods = event.modifiers();
        let toggle = mods.platform || mods.control;
        if !busy && event.click_count() == 2 && !toggle && !mods.shift {
            self.handle_connection_action(ConnectionAction::OpenOrConnect(id.into()), window, cx);
            return;
        }
        self.select_connection(id, toggle, mods.shift, window, cx);
    }

    pub(crate) fn select_connection(
        &mut self,
        id: &str,
        toggle: bool,
        range: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let order = self.visible_connection_ids(cx);
        self.connection_ui.select(id, &order, toggle, range);
        window.focus(&self.connection_ui.table_focus, cx);
        cx.notify();
    }

    fn refresh_list(&mut self, cx: &mut Context<Self>) {
        let loaded = self.config_store.load_readonly();
        if !loaded.loaded_from_disk || loaded.warning.is_some() {
            return;
        }
        let current = &mut self.config_info.state;
        if let Some(editor) = &mut self.connection_ui.editor {
            for conn in &loaded.state.connections {
                if let Some(prev) = current.connections.iter().find(|c| c.id == conn.id) {
                    editor.sync_marks(&conn.id, prev.marks, conn.marks);
                }
            }
        }
        current.connections = loaded.state.connections;
        current.connection_groups = loaded.state.connection_groups;
        current.group_jump_hosts = loaded.state.group_jump_hosts;
        current.port_forwards = loaded.state.port_forwards;
        current.commands = loaded.state.commands;
        self.config_info.loaded_from_disk = true;
        self.config_info.warning = None;
        self.reset_missing_connection_group();
        let ids = self.visible_connection_ids(cx);
        self.connection_ui.selected.retain(|id| ids.contains(id));
        self.terminal_workspace.update(cx, |ws, cx| {
            ws.set_port_forwards(self.config_info.state.port_forwards.clone());
            ws.sync_port_forward_ticker(cx);
            ws.recheck_retries(cx);
            cx.notify();
        });
        cx.notify();
    }

    /// Editing a bastion can revoke MCP access on dependent profiles too.
    pub(super) fn refresh_after_route_edit(&mut self, cx: &mut Context<Self>) {
        if self
            .config_info
            .state
            .connections
            .iter()
            .any(|c| c.mcp_allowed)
        {
            self.refresh_list(cx);
        }
        Self::publish_route_change(cx);
    }

    /// A single notification for the broker and all sibling windows. The
    /// originating window either applied a mutation result or reloaded the list.
    pub(super) fn publish_route_change(cx: &mut Context<Self>) {
        if let Some(service) = cx
            .try_global::<crate::app::mcp::State>()
            .and_then(|state| state.service.as_ref())
        {
            service.refresh_access();
        }
        let origin = cx.entity_id();
        cx.set_global(ListChanged(origin));
    }

    pub(in crate::app) fn refresh_mcp_connections(&mut self, cx: &mut Context<Self>) {
        self.refresh_list(cx);
        Self::publish_route_change(cx);
    }

    fn commit_organization(
        &mut self,
        change: ConnectionChange,
        expected: &LegacyConfigState,
        cx: &mut Context<Self>,
    ) -> bool {
        if let Err(error) = self
            .config_store
            .apply_connection_change_checked(&change, expected)
        {
            self.refresh_list(cx);
            self.report_connection_result(
                false,
                Message::Failure("保存失败。", error.to_string()),
                false,
                cx,
            );
            cx.notify();
            return false;
        }
        self.connection_ui.feedback = None;
        self.refresh_mcp_connections(cx);
        true
    }

    // Only clone the redacted connection fields relevant to the transaction.
    // Unrelated command logs and AI records can be much larger than the list.
    fn list_snapshot(&self) -> LegacyConfigState {
        let state = &self.config_info.state;
        LegacyConfigState {
            connections: state.connections.clone(),
            connection_groups: state.connection_groups.clone(),
            group_jump_hosts: state.group_jump_hosts.clone(),
            port_forwards: state.port_forwards.clone(),
            settings: kun_proto::Settings {
                mcp_policy: state.settings.mcp_policy,
                mcp_allow_all_ssh: state.settings.mcp_allow_all_ssh,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    fn commit_current(&mut self, change: ConnectionChange, cx: &mut Context<Self>) -> bool {
        let snapshot = self.list_snapshot();
        self.commit_organization(change, &snapshot, cx)
    }

    pub(crate) fn reorder_connections(
        &mut self,
        ids: Vec<String>,
        anchor: String,
        after: bool,
        cx: &mut Context<Self>,
    ) {
        if !ids.is_empty()
            && self
                .connection_ui
                .columns
                .is_manual(&self.connection_ui.filter)
            && self.connection_ui.progress.is_none()
        {
            self.commit_current(ConnectionChange::Reorder { ids, anchor, after }, cx);
        }
    }

    pub(crate) fn reorder_group(
        &mut self,
        group: String,
        anchor: String,
        after: bool,
        cx: &mut Context<Self>,
    ) {
        if group != anchor && self.connection_ui.progress.is_none() {
            self.commit_current(
                ConnectionChange::ReorderGroup {
                    group,
                    anchor,
                    after,
                },
                cx,
            );
        }
    }

    pub(crate) fn favorite_connections(&mut self, ids: Vec<String>, cx: &mut Context<Self>) {
        self.mark_profiles(ids, Mark::Favorite, true, cx);
    }

    fn mark_profiles(&mut self, ids: Vec<String>, mark: Mark, on: bool, cx: &mut Context<Self>) {
        if self.connection_ui.progress.is_some() {
            return;
        }
        let mut changes = Vec::new();
        for id in ids {
            let Some(conn) = self.saved_connection(&id) else {
                return;
            };
            let mut marks = conn.marks;
            mark.set(&mut marks, on);
            if marks != conn.marks {
                changes.push((id, marks));
            }
        }
        if !changes.is_empty() {
            self.commit_current(ConnectionChange::Marks(changes), cx);
        }
    }

    pub(crate) fn run_batch(
        &mut self,
        ids: Vec<String>,
        action: BatchAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if ids.is_empty() || self.connection_ui.progress.is_some() {
            return;
        }
        if matches!(&action, BatchAction::Mcp(_))
            && self.config_info.state.settings.mcp_allow_all_ssh
        {
            return;
        }
        let visible: BTreeSet<_> = self.visible_connection_ids(cx).into_iter().collect();
        if !ids.iter().all(|id| visible.contains(id)) {
            window.push_notification(
                warning_notification(
                    t(
                        "列表已变化，请重新选择。",
                        "The list changed. Select the connections again.",
                    ),
                    cx,
                ),
                cx,
            );
            return;
        }
        let change = match action {
            BatchAction::Move(group) => return self.move_connections(ids, group, window, cx),
            BatchAction::Mark(mark, on) => return self.mark_profiles(ids, mark, on, cx),
            BatchAction::Jump(mode, host) => Some(ConnectionChange::Jump(ids.clone(), mode, host)),
            BatchAction::Login(command) => Some(ConnectionChange::Login(ids.clone(), command)),
            BatchAction::Reconnect(value) => Some(ConnectionChange::Reconnect(ids.clone(), value)),
            BatchAction::Mcp(McpAccess::Mode(mode)) => {
                Some(ConnectionChange::McpPolicy(ids.clone(), mode))
            }
            BatchAction::Mcp(McpAccess::Inherit) => Some(ConnectionChange::Mcp(ids.clone(), true)),
            BatchAction::Mcp(McpAccess::Deny) => Some(ConnectionChange::Mcp(ids.clone(), false)),
            BatchAction::Connect => None,
        };
        let targets: Vec<_> = ids
            .iter()
            .filter_map(|id| self.saved_ssh_connection(id))
            .collect();
        if targets.len() != ids.len() {
            return;
        }
        let mut expected = self.list_snapshot();
        if matches!(change, Some(ConnectionChange::Login(..))) {
            expected.commands = self.config_store.load_readonly().state.commands;
        }
        let mut grant_policy = None;
        let title = match &change {
            Some(ConnectionChange::Login(_, id)) if !id.is_empty() => {
                let Some(cmd) = expected.commands.commands.iter().find(|cmd| &cmd.id == id) else {
                    return;
                };
                let title = if cmd.title.is_empty() {
                    &cmd.name
                } else {
                    &cmd.title
                };
                if english() {
                    format!(
                        "Run “{title}” on login and reconnect for {} servers?",
                        ids.len()
                    )
                } else {
                    format!(
                        "为 {} 台服务器设置登录和重连时自动运行「{title}」？",
                        ids.len()
                    )
                }
            }
            Some(ConnectionChange::Login(..)) => t(
                "清除所选连接的登录命令？",
                "Clear login commands for these servers?",
            )
            .into(),
            Some(ConnectionChange::Jump(_, mode, id)) => {
                let jump = match mode {
                    JumpHostMode::Direct => tr("直连"),
                    JumpHostMode::Inherit => t("跟随分组", "Inherit from group"),
                    JumpHostMode::Custom => self
                        .saved_connection(id)
                        .map(|c| c.name.as_str())
                        .unwrap_or("—"),
                };
                if english() {
                    format!("Change jump host to {jump} for {} servers?", ids.len())
                } else {
                    format!("将 {} 台服务器的跳板机设为「{jump}」？", ids.len())
                }
            }
            Some(ConnectionChange::Mcp(_, true)) => {
                let global = expected.settings.mcp_policy;
                grant_policy = Some(global);
                mcp_grant_title(McpAccess::Inherit.label(global), ids.len())
            }
            Some(ConnectionChange::McpPolicy(_, mode)) => {
                grant_policy = Some(*mode);
                mcp_grant_title(policy_label(*mode), ids.len())
            }
            Some(ConnectionChange::Mcp(_, false)) => {
                if self.commit_organization(change.unwrap(), &expected, cx) {
                    window.push_notification(
                        notice_notification(t("已撤销 MCP 访问", "MCP access revoked"), cx),
                        cx,
                    );
                }
                return;
            }
            Some(ConnectionChange::Reconnect(..)) => {
                if self.commit_organization(change.unwrap(), &expected, cx) {
                    window.push_notification(
                        notice_notification(
                            t("已更新自动重连设置", "Reconnect settings updated"),
                            cx,
                        ),
                        cx,
                    );
                }
                return;
            }
            None => {
                if english() {
                    format!(
                        "Open {} SSH tabs and run their assigned login commands?",
                        ids.len()
                    )
                } else {
                    format!("新建 {} 个 SSH 标签并执行各自绑定的登录命令？", ids.len())
                }
            }
            _ => return,
        };
        let mut lines: Vec<_> = targets.iter().take(9).map(endpoint).collect();
        if targets.len() > lines.len() {
            let remaining = targets.len() - lines.len();
            lines.push(if english() {
                format!("… and {remaining} more")
            } else {
                format!("另有 {remaining} 台")
            });
        }
        if let Some(mode) = grant_policy {
            lines.insert(0, policy_hint(mode).into());
            lines.insert(0, t(
                "本机 MCP 客户端可查看以下连接的别名、主机地址和端口。此设置在重启后仍然有效。",
                "Local MCP clients can see the following aliases, host addresses and ports. This setting persists after restart.",
            ).into());
        }
        let details = lines.join("\n");
        let confirm = if grant_policy == Some(McpPolicy::Open) {
            t("启用放开模式", "Enable open mode")
        } else if change.is_none() {
            tr("连接")
        } else {
            tr("保存")
        };
        let answer = window.prompt(
            PromptLevel::Warning,
            &title,
            Some(&details),
            &[tr("取消"), confirm],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if answer.await.ok() != Some(1) {
                return;
            }
            let _ = this.update_in(cx, |app, window, cx| {
                if let Some(change) = change {
                    if grant_policy.is_some() && app.config_info.state.settings.mcp_allow_all_ssh {
                        return;
                    }
                    if app.commit_organization(change, &expected, cx) {
                        window.push_notification(
                            notice_notification(
                                t("已更新所选连接", "Selected connections updated"),
                                cx,
                            ),
                            cx,
                        );
                    }
                } else {
                    let latest = app.config_store.load_readonly().state;
                    if targets
                        .iter()
                        .any(|target| !latest.connections.contains(target))
                        || latest.group_jump_hosts != expected.group_jump_hosts
                    {
                        window.push_notification(
                            warning_notification(
                                t(
                                    "连接配置已变化，请重新选择。",
                                    "Profiles changed. Select again.",
                                ),
                                cx,
                            ),
                            cx,
                        );
                        return;
                    }
                    app.connection_ui.clear_selection();
                    app.current_tab = MainTab::Terminal;
                    for conn in targets {
                        let notice = app.resolved_jump_connecting_notice(&conn);
                        let id = app
                            .terminal_workspace
                            .update(cx, |ws, cx| ws.open_batch_ssh(&conn, notice, window, cx));
                        app.connect_ssh_pane(id, conn, window, cx);
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn copy_endpoint(
        &self,
        id: &str,
        ssh: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(conn) = self.saved_connection(id) else {
            return;
        };
        let text = if ssh {
            let Ok(chain) = kun_core::resolve_jump_chain(
                conn,
                &self.config_info.state.connections,
                &self.config_info.state.group_jump_hosts,
            ) else {
                window.push_notification(warning_notification(tr("链路异常"), cx), cx);
                return;
            };
            let Some(line) = ssh_command(conn, &chain.hops) else {
                window.push_notification(
                    warning_notification(
                        t(
                            "主机或用户名格式不支持复制为 SSH 命令",
                            "This host or username cannot be copied as an SSH command",
                        ),
                        cx,
                    ),
                    cx,
                );
                return;
            };
            line
        } else {
            conn.host.trim().to_owned()
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        window.push_notification(
            notice_notification(
                if ssh {
                    tr("命令已复制")
                } else {
                    t("已复制服务器地址", "Host copied")
                },
                cx,
            ),
            cx,
        );
    }
}

fn t(zh: &'static str, en: &'static str) -> &'static str {
    if english() { en } else { zh }
}
fn mcp_grant_title(label: impl std::fmt::Display, count: usize) -> String {
    if english() {
        let noun = if count == 1 {
            "connection"
        } else {
            "connections"
        };
        format!("Set MCP access to “{label}” for {count} SSH {noun}?")
    } else {
        format!("将 {count} 个 SSH 连接的 MCP 访问设为「{label}」？")
    }
}

fn endpoint(c: &Connection) -> String {
    let production = if c.marks.production {
        t("[生产] ", "[PROD] ")
    } else {
        ""
    };
    let line = format!(
        "{production}{}  ·  {}@{}:{}",
        c.name, c.username, c.host, c.port
    );
    crate::app::mcp::preview(&line, false)
}

fn ssh_command(conn: &Connection, hops: &[Connection]) -> Option<String> {
    fn address(c: &Connection, jump: bool) -> Option<String> {
        let user = c.username.trim();
        let host = c.host.trim().trim_start_matches('[').trim_end_matches(']');
        if [host, user].iter().any(|s| {
            s.is_empty()
                || s.starts_with('-')
                || !s
                    .chars()
                    .all(|ch| ch.is_alphanumeric() || "_.:-".contains(ch))
        }) {
            return None;
        }
        let port = if c.port > 0 { c.port } else { 22 };
        let host = if jump && host.contains(':') {
            format!("[{host}]")
        } else {
            host.to_owned()
        };
        let suffix = if jump && port != 22 {
            format!(":{port}")
        } else {
            String::new()
        };
        Some(format!("{user}@{host}{suffix}"))
    }
    let mut cmd = "ssh".to_owned();
    if conn.port > 0 && conn.port != 22 {
        cmd.push_str(&format!(" -p {}", conn.port));
    }
    if !hops.is_empty() {
        let hops = hops
            .iter()
            .map(|c| address(c, true))
            .collect::<Option<Vec<_>>>()?;
        cmd.push_str(&format!(" -J {}", hops.join(",")));
    }
    Some(format!("{cmd} {}", address(conn, false)?))
}
