use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::base::{Checkbox, CheckboxState, FocusTrapElement, Popover, TestSupportExt};
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Disableable, Icon, Selectable, Sizable, WindowExt};
use gpui_kit::{
    Anchor, AnyElement, App, AppContext, Bounds, ClipboardItem, Context, Div, Entity, FocusHandle,
    Focusable, FontWeight, KeyDownEvent, MouseButton, Role, SharedString, Stateful, Task,
    WeakEntity, Window, div, point, prelude::*, px, size,
};
use kun_core::ConfigStore;
use kun_core::forward::{
    DetectedService, PortForwardManager, PortForwardSnapshot, PortForwardStatus,
    bind_hosts_overlap, format_bytes, format_uptime, is_local_port_available, next_free_local_port,
    next_free_remote_port,
};
use kun_proto::{
    Connection, PortForwardDirection, PortForwardKind, PortForwardRule, PortForwardScope,
};
use uuid::Uuid;

use super::{KunTheme, PanelScroll, TerminalWorkspace};
use crate::i18n::{Message, english, tr};
use crate::persistence::DesktopRuntime;
use crate::terminal_view::{DetectedPortEvent, TerminalSessionStatus};
use crate::views::connections::marks;
use crate::views::controls::{
    action_button, compact_button, enter_backdrop, enter_dialog, enter_feedback,
    enter_floating_popover, enter_floating_popover_above, enter_panel, error_notification,
    icon_button, micro_button, notice_notification, small_icon_button, toggle_button,
    warning_notification,
};

const DETECTED_PILL_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_DETECTED_PILLS: usize = 3;

#[derive(Default)]
struct DetectedServices {
    // Services are append-only. Their indices stay stable when a pill is closed.
    services: Vec<DetectedService>,
    pills: BTreeMap<usize, Task<()>>,
}

#[derive(Clone, Copy)]
enum ModalPortWarning {
    InvalidLocalPort,
    InvalidRemotePort,
    InvalidSocksHost,
    LocalPortInUse { port: u16, suggested: u16 },
    RemotePortInUse { port: u16, suggested: u16 },
}

pub(super) struct PortForwardModal {
    editing_rule_id: Option<String>,
    connection: Connection,
    scope: PortForwardScope,
    selected_group: String,
    focus_handle: FocusHandle,
    direction: PortForwardDirection,
    kind: PortForwardKind,
    name: Entity<InputState>,
    local_host: Entity<InputState>,
    local_port: Entity<InputState>,
    remote_host: Entity<InputState>,
    remote_port: Entity<InputState>,
    auto_start: bool,
    open_browser: bool,
    error: Option<String>,
    port_warning: Option<ModalPortWarning>,
    override_notice: Option<String>,
}

pub(super) struct PortForwardPanel {
    rules: Vec<PortForwardRule>,
    rules_scroll: PanelScroll,
    local_selection: Option<String>,
    detected: HashMap<String, DetectedServices>,
    suggested_ports: HashMap<(String, String), u16>,
    starting: HashSet<(String, String)>,
    pending_delete: Option<String>,
    modal: Option<PortForwardModal>,
    ticker: Option<Task<()>>,
    conn_search: Entity<InputState>,
}

impl PortForwardPanel {
    pub(super) fn new(window: &mut Window, cx: &mut Context<TerminalWorkspace>) -> Self {
        let conn_search = cx.new(|cx| InputState::new(window, cx));
        crate::i18n::placeholder(&conn_search, "搜索服务器、IP、用户名...", window, cx);
        cx.subscribe(&conn_search, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        Self {
            rules: Vec::new(),
            rules_scroll: PanelScroll::default(),
            local_selection: None,
            detected: HashMap::new(),
            suggested_ports: HashMap::new(),
            starting: HashSet::new(),
            pending_delete: None,
            modal: None,
            ticker: None,
            conn_search,
        }
    }
}

struct ForwardTarget {
    connection: Connection,
    is_live: bool,
    // Only local terminals can choose a different SSH profile.
    choices: Vec<Connection>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ConnectionPickerItem {
    id: String,
    name: String,
    address: String,
    is_live: bool,
    rule_count: usize,
    running_count: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ResolvedConnectionRule {
    rule: PortForwardRule,
    /// When a shared rule conflicts with a private rule on this connection,
    /// holds the overriding private rule's name.
    overridden_by: Option<String>,
}

fn is_loopback_forward_host(host: &str) -> bool {
    matches!(
        host.trim().to_ascii_lowercase().as_str(),
        "127.0.0.1" | "localhost" | "::1" | "[::1]"
    )
}

fn format_forward_host_port(host: &str, port: u16) -> String {
    let host = host.trim();
    let bare = host
        .strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
        .unwrap_or(host);
    if bare.contains(':') {
        format!("[{bare}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

fn socks_proxy_command(host: &str, port: u16) -> String {
    format!(
        "export ALL_PROXY=socks5h://{}",
        format_forward_host_port(host, port)
    )
}

fn group_display_label(group: &str) -> String {
    let trimmed = group.trim();
    if trimmed.is_empty() {
        tr("默认").to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn collect_ssh_groups(
    connections: &[Connection],
    explicit_groups: &[String],
    ensure_group: Option<&str>,
) -> Vec<(String, usize)> {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for conn in connections {
        if conn.id.is_empty() || crate::app::connections::is_ftp(conn) {
            continue;
        }
        *counts.entry(conn.group.trim().to_owned()).or_insert(0) += 1;
    }
    for group in explicit_groups {
        let trimmed = group.trim();
        if !trimmed.is_empty() {
            counts.entry(trimmed.to_owned()).or_insert(0);
        }
    }
    if let Some(group) = ensure_group {
        counts.entry(group.trim().to_owned()).or_insert(0);
    }
    counts.into_iter().collect()
}

fn rules_conflict_on_endpoint(a: &PortForwardRule, b: &PortForwardRule) -> bool {
    if a.direction != b.direction {
        return false;
    }
    match a.direction {
        PortForwardDirection::Local => {
            a.local_port == b.local_port && bind_hosts_overlap(&a.local_host, &b.local_host)
        }
        PortForwardDirection::Remote => {
            a.remote_port == b.remote_port && bind_hosts_overlap(&a.remote_host, &b.remote_host)
        }
    }
}

fn resolve_rules_for_connection(
    all_rules: &[PortForwardRule],
    conn: &Connection,
) -> Vec<ResolvedConnectionRule> {
    let private_rules: Vec<&PortForwardRule> = all_rules
        .iter()
        .filter(|rule| !rule.is_shared() && rule.connection_id == conn.id)
        .collect();
    let mut effective = Vec::new();
    let mut overridden = Vec::new();

    for rule in all_rules {
        if !rule.applies_to(conn) {
            continue;
        }
        if rule.is_shared() {
            if let Some(winner) = private_rules
                .iter()
                .find(|priv_rule| rules_conflict_on_endpoint(priv_rule, rule))
            {
                overridden.push(ResolvedConnectionRule {
                    rule: rule.clone(),
                    overridden_by: Some(winner.name.clone()),
                });
            } else {
                effective.push(ResolvedConnectionRule {
                    rule: rule.clone(),
                    overridden_by: None,
                });
            }
        } else {
            effective.push(ResolvedConnectionRule {
                rule: rule.clone(),
                overridden_by: None,
            });
        }
    }

    effective.extend(overridden);
    effective
}

fn connection_display_name(conn: &Connection) -> String {
    let name = conn.name.trim();
    if name.is_empty() {
        conn.host.clone()
    } else {
        name.to_owned()
    }
}

fn connection_address(conn: &Connection) -> String {
    let port = if (1..=65535).contains(&conn.port) {
        conn.port
    } else {
        22
    };
    let host = if conn.host.contains(':') && !conn.host.starts_with('[') {
        format!("[{}]", conn.host)
    } else {
        conn.host.clone()
    };
    format!("{}@{host}:{port}", conn.username)
}

fn build_connection_picker_items(
    connections: &[Connection],
    live_ids: &HashSet<String>,
    rule_counts: &HashMap<String, (usize, usize)>,
    query: &str,
) -> Vec<ConnectionPickerItem> {
    let needle = query.trim().to_lowercase();
    let mut indexed: Vec<(usize, bool, bool, String, ConnectionPickerItem)> = connections
        .iter()
        .enumerate()
        .filter_map(|(idx, conn)| {
            let name = connection_display_name(conn);
            let address = connection_address(conn);
            if !needle.is_empty()
                && ![
                    name.as_str(),
                    conn.host.as_str(),
                    conn.username.as_str(),
                    conn.group.as_str(),
                    address.as_str(),
                ]
                .into_iter()
                .any(|field| field.to_lowercase().contains(&needle))
            {
                return None;
            }
            let is_live = live_ids.contains(&conn.id);
            let (rule_count, running_count) = rule_counts.get(&conn.id).copied().unwrap_or((0, 0));
            Some((
                idx,
                conn.marks.pinned,
                conn.marks.favorite,
                marks::recent_sort_key(&conn.last_connected).to_owned(),
                ConnectionPickerItem {
                    id: conn.id.clone(),
                    name,
                    address,
                    is_live,
                    rule_count,
                    running_count,
                },
            ))
        })
        .collect();

    indexed.sort_by(
        |(idx_a, pin_a, fav_a, rec_a, item_a), (idx_b, pin_b, fav_b, rec_b, item_b)| {
            (
                !item_a.is_live,
                item_a.rule_count == 0,
                !*pin_a,
                !*fav_a,
                Reverse(rec_a.as_str()),
                idx_a,
            )
                .cmp(&(
                    !item_b.is_live,
                    item_b.rule_count == 0,
                    !*pin_b,
                    !*fav_b,
                    Reverse(rec_b.as_str()),
                    idx_b,
                ))
        },
    );
    indexed.into_iter().map(|(_, _, _, _, item)| item).collect()
}

impl TerminalWorkspace {
    pub(crate) fn set_port_forwards(&mut self, rules: Vec<PortForwardRule>) {
        self.port_forwards.rules = rules;
    }

    pub(crate) fn sync_port_forwards(
        &mut self,
        rules: Vec<PortForwardRule>,
        removed_rule_ids: &[String],
        cx: &mut Context<Self>,
    ) {
        if !removed_rule_ids.is_empty() {
            if let Some(manager) = port_forward_manager(cx) {
                for id in removed_rule_ids {
                    manager.clear_state(id);
                }
            }
            self.port_forwards
                .starting
                .retain(|(id, _)| !removed_rule_ids.iter().any(|removed| removed == id));
            self.port_forwards
                .suggested_ports
                .retain(|(id, _), _| !removed_rule_ids.iter().any(|removed| removed == id));
        }
        self.port_forwards.rules = rules;
        self.sync_port_forward_ticker(cx);
        cx.notify();
    }

    pub(crate) fn open_shared_port_forward_modal(
        &mut self,
        group: String,
        seed: Option<PortForwardRule>,
        fallback_conn: Connection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(rule) = seed {
            self.open_port_forward_modal_with(fallback_conn, Some(rule), true, window, cx);
        } else {
            let trimmed_group = group.trim().to_owned();
            let default_port = self
                .local_port_conflict_for_modal(
                    PortForwardScope::Shared,
                    &fallback_conn,
                    &trimmed_group,
                    "127.0.0.1",
                    3000,
                    None,
                    cx,
                )
                .unwrap_or(3000);
            let draft = PortForwardRule {
                id: String::new(),
                scope: PortForwardScope::Shared,
                connection_id: String::new(),
                group: trimmed_group,
                name: String::new(),
                direction: PortForwardDirection::Local,
                kind: PortForwardKind::Fixed,
                local_host: "127.0.0.1".into(),
                local_port: default_port,
                remote_host: "127.0.0.1".into(),
                remote_port: 3000,
                auto_start: false,
                open_browser: false,
            };
            self.open_port_forward_modal_with(fallback_conn, Some(draft), false, window, cx);
        }
    }

    pub(crate) fn remove_connection_port_forwards(
        &mut self,
        connection_id: &str,
        cx: &mut Context<Self>,
    ) {
        self.port_forwards
            .rules
            .retain(|rule| rule.is_shared() || rule.connection_id != connection_id);
        self.port_forwards.suggested_ports.retain(|(id, cid), _| {
            cid != connection_id && self.port_forwards.rules.iter().any(|rule| rule.id == *id)
        });
        self.port_forwards
            .starting
            .retain(|(_, cid)| cid != connection_id);
        self.port_forwards.detected.remove(connection_id);
        if self.port_forwards.local_selection.as_deref() == Some(connection_id) {
            self.port_forwards.local_selection = None;
        }
        if let Some(modal) = &self.port_forwards.modal
            && modal.scope == PortForwardScope::Private
            && modal.connection.id == connection_id
        {
            self.port_forwards.modal = None;
        }
        self.sync_port_forward_ticker(cx);
        cx.notify();
    }

    pub(super) fn record_detected_port(
        &mut self,
        event: &DetectedPortEvent,
        cx: &mut Context<Self>,
    ) {
        if event.connection_id.is_empty() {
            return;
        }
        let entries = self
            .port_forwards
            .detected
            .entry(event.connection_id.clone())
            .or_default();
        if entries.services.iter().any(|existing| {
            existing.host == event.service.host && existing.port == event.service.port
        }) {
            return;
        }
        let index = entries.services.len();
        entries.services.push(event.service.clone());
        let conn_id = event.connection_id.clone();
        let timer = cx.background_executor().timer(DETECTED_PILL_TIMEOUT);
        let task = cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |ws, cx| ws.dismiss_detected_pill(&conn_id, index, cx));
        });
        entries.pills.insert(index, task);
        if entries.pills.len() > MAX_DETECTED_PILLS {
            entries.pills.pop_first();
        }
        cx.notify();
    }

    fn dismiss_detected_pill(&mut self, conn_id: &str, index: usize, cx: &mut Context<Self>) {
        if let Some(entries) = self.port_forwards.detected.get_mut(conn_id)
            && entries.pills.remove(&index).is_some()
        {
            cx.notify();
        }
    }

    pub(crate) fn auto_start_port_forwards(
        &mut self,
        conn: Connection,
        hops: Vec<Connection>,
        keepalive: i32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let candidates: Vec<PortForwardRule> =
            resolve_rules_for_connection(&self.port_forwards.rules, &conn)
                .into_iter()
                .filter(|item| item.overridden_by.is_none() && item.rule.auto_start)
                .map(|item| item.rule)
                .collect();
        for rule in candidates {
            if self.is_rule_active_or_starting(&rule.id, &conn.id, cx) {
                continue;
            }
            self.start_port_forward_rule_with_connection(
                rule,
                conn.clone(),
                hops.clone(),
                keepalive,
                false,
                None,
                window,
                cx,
            );
        }
    }

    pub(super) fn dismiss_forward_delete(&mut self) -> bool {
        if self.port_forwards.pending_delete.take().is_some() {
            self.port_forwards.rules_scroll.restore();
            return true;
        }
        false
    }

    pub(crate) fn sync_port_forward_ticker(&mut self, cx: &mut Context<Self>) {
        if !self.forwards_visible() || !self.has_active_port_forwards(cx) {
            self.port_forwards.ticker = None;
            return;
        }
        if self.port_forwards.ticker.is_some() {
            return;
        }
        self.port_forwards.ticker = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let keep_running = this.update(cx, |ws, cx| {
                    if !ws.forwards_visible() || !ws.has_active_port_forwards(cx) {
                        ws.port_forwards.ticker = None;
                        false
                    } else {
                        cx.notify();
                        true
                    }
                });
                if !matches!(keep_running, Ok(true)) {
                    break;
                }
            }
        }));
    }

    fn has_active_port_forwards(&self, cx: &App) -> bool {
        if !self.port_forwards.starting.is_empty() {
            return true;
        }
        port_forward_manager(cx).is_some_and(|manager| manager.has_any_active())
    }

    fn is_rule_active_or_starting(&self, rule_id: &str, connection_id: &str, cx: &App) -> bool {
        if self
            .port_forwards
            .starting
            .contains(&(rule_id.to_owned(), connection_id.to_owned()))
        {
            return true;
        }
        port_forward_manager(cx)
            .and_then(|manager| manager.snapshot_for(rule_id, connection_id))
            .is_some_and(|snap| {
                matches!(
                    snap.status,
                    PortForwardStatus::Running | PortForwardStatus::Starting
                )
            })
    }

    fn is_connection_live_in_workspace(&self, conn_id: &str, cx: &App) -> bool {
        self.panes.values().any(|pane| {
            let view = pane.read(cx);
            view.connection_id.as_deref() == Some(conn_id)
                && view.status == TerminalSessionStatus::Active
        })
    }

    fn active_target_connection(&self, cx: &App) -> Result<ForwardTarget, &'static str> {
        if let Some(pane) = self.focused_pane_entity()
            && let view = pane.read(cx)
            && let Some(id) = view.connection_id.as_deref()
        {
            // Never fall back to another profile when the SSH pane's target disappears.
            // Restored offline placeholders have no original endpoint to compare.
            let session = self
                .recovery
                .session(&view.pane_id)
                .filter(|s| !s.host.is_empty());
            let connection = self
                .app
                .read_with(cx, |app, _| app.saved_ssh_connection(id))
                .ok()
                .flatten()
                .filter(|conn| session.is_none_or(|s| super::files::same_server(s, conn)))
                .ok_or("SSH 连接配置已移除或目标已更改，请重新连接。")?;
            return Ok(ForwardTarget {
                connection,
                is_live: view.status == TerminalSessionStatus::Active,
                choices: Vec::new(),
            });
        }

        let choices = self
            .app
            .read_with(cx, |app, _| app.saved_ssh_connections())
            .unwrap_or_default();
        let selected = self.port_forwards.local_selection.as_deref();
        let connection = choices
            .iter()
            .find(|c| Some(c.id.as_str()) == selected)
            .or_else(|| {
                choices
                    .iter()
                    .find(|c| self.is_connection_live_in_workspace(&c.id, cx))
            })
            .or_else(|| choices.first())
            .ok_or("请先在连接管理中添加 SSH 服务器")?
            .clone();
        Ok(ForwardTarget {
            is_live: self.is_connection_live_in_workspace(&connection.id, cx),
            connection,
            choices,
        })
    }

    fn persist_port_forwards(
        &mut self,
        edit: impl FnOnce(&mut Vec<PortForwardRule>),
        cx: &mut Context<Self>,
    ) -> bool {
        match ConfigStore::default_store().update_port_forwards(edit) {
            Ok(rules) => {
                self.port_forwards.rules = rules.clone();
                let _ = self.app.update(cx, |app, _| {
                    app.update_port_forwards_cache(rules);
                });
                cx.notify();
                true
            }
            Err(err) => {
                self.emit_log(
                    "danger",
                    Message::Failure("保存端口转发失败。", err.to_string()),
                    cx,
                );
                false
            }
        }
    }

    fn start_port_forward_rule(
        &mut self,
        rule: PortForwardRule,
        connection_id: &str,
        allow_open_browser: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target_conn_id = if !connection_id.trim().is_empty() {
            connection_id.trim()
        } else {
            rule.connection_id.trim()
        };
        let resolved = self
            .app
            .read_with(cx, |app, _| app.resolved_ssh_route(target_conn_id));
        let (conn, hops, keepalive) = match resolved {
            Ok(Ok(tuple)) => tuple,
            Ok(Err(err)) => {
                let message = crate::i18n::error(&err);
                window.push_notification(
                    error_notification(message.clone(), cx).id::<PortForwardRule>(),
                    cx,
                );
                self.emit_log("warning", Message::Failure("端口转发失败。", message), cx);
                return;
            }
            Err(_) => {
                let message = tr("找不到该转发规则对应的 SSH 连接配置。");
                window
                    .push_notification(error_notification(message, cx).id::<PortForwardRule>(), cx);
                return;
            }
        };
        self.start_port_forward_rule_with_connection(
            rule,
            conn,
            hops,
            keepalive,
            allow_open_browser,
            self.forwards_visible()
                .then(|| self.port_forwards.rules_scroll.handle.offset().y),
            window,
            cx,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn start_port_forward_rule_with_connection(
        &mut self,
        rule: PortForwardRule,
        conn: Connection,
        hops: Vec<Connection>,
        keepalive: i32,
        allow_open_browser: bool,
        manual_scroll_offset: Option<gpui_kit::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(manager) = port_forward_manager(cx) else {
            return;
        };
        let rule_id = rule.id.clone();
        let conn_id = conn.id.clone();
        let key = (rule_id.clone(), conn_id.clone());
        if !self.port_forwards.starting.insert(key.clone()) {
            return;
        }
        self.port_forwards.suggested_ports.remove(&key);
        self.sync_port_forward_ticker(cx);
        cx.notify();

        let rule_for_worker = rule.clone();
        let work = cx.background_executor().spawn(async move {
            manager.start_with_hops(&rule_for_worker, &conn, &hops, keepalive)
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |ws, window, cx| {
                ws.port_forwards.starting.remove(&key);
                // Only follow a user-initiated result while the same list is
                // still in view. Background starts and ticker updates stay put.
                if ws.forwards_visible()
                    && manual_scroll_offset == Some(ws.port_forwards.rules_scroll.handle.offset().y)
                    && ws.port_forwards.pending_delete.is_none()
                    && ws.active_target_connection(cx).is_ok_and(|target| {
                        target.connection.id == conn_id && rule.applies_to(&target.connection)
                    })
                {
                    ws.port_forwards.rules_scroll.request(rule_id.clone());
                }
                match result {
                    Ok(()) => {
                        ws.port_forwards.suggested_ports.remove(&key);
                        ws.sync_port_forward_ticker(cx);
                        let started_msg = if english() {
                            format!("Started {}", rule.name)
                        } else {
                            format!("已启动 {}", rule.name)
                        };
                        let start_warning = port_forward_manager(cx)
                            .and_then(|mgr| mgr.snapshot_for(&rule_id, &conn_id))
                            .and_then(|snap| snap.warning);
                        if let Some(warn) = start_warning {
                            let warn_text = translate_forward_text(&warn);
                            window.push_notification(
                                warning_notification(warn_text.clone(), cx).id::<PortForwardRule>(),
                                cx,
                            );
                            ws.emit_log(
                                "warning",
                                Message::Named(
                                    "已启动端口转发",
                                    format!("{} · {warn_text}", rule.name),
                                ),
                                cx,
                            );
                        } else {
                            window.push_notification(
                                notice_notification(started_msg, cx).id::<PortForwardRule>(),
                                cx,
                            );
                            ws.emit_log(
                                "success",
                                Message::Named("已启动端口转发", rule.name.clone()),
                                cx,
                            );
                        }
                        if allow_open_browser
                            && rule.open_browser
                            && rule.direction == PortForwardDirection::Local
                        {
                            ws.open_forwarded_url(&rule.local_host, rule.local_port, window, cx);
                        }
                    }
                    Err(err) => {
                        let port_in_use = port_forward_manager(cx)
                            .and_then(|mgr| mgr.snapshot_for(&rule_id, &conn_id))
                            .is_some_and(|snap| {
                                matches!(
                                    snap.status,
                                    PortForwardStatus::Error {
                                        port_in_use: true,
                                        ..
                                    }
                                )
                            });
                        if port_in_use {
                            let alt = match rule.direction {
                                PortForwardDirection::Local => {
                                    let excluded = ws.occupied_ports_excluding(Some(&rule.id), cx);
                                    next_free_local_port(
                                        &rule.local_host,
                                        rule.local_port,
                                        &excluded,
                                    )
                                }
                                PortForwardDirection::Remote => {
                                    let excluded = ws.occupied_remote_ports_excluding(
                                        &conn_id,
                                        Some(&rule.id),
                                        cx,
                                    );
                                    next_free_remote_port(rule.remote_port, &excluded)
                                }
                            };
                            if let Some(alt) = alt {
                                ws.port_forwards.suggested_ports.insert(key.clone(), alt);
                            }
                        }
                        ws.sync_port_forward_ticker(cx);
                        let detail = translate_forward_text(&err.to_string());
                        ws.emit_log(
                            "warning",
                            Message::Failure("端口转发失败。", detail.clone()),
                            cx,
                        );
                        window.push_notification(
                            error_notification(detail, cx).id::<PortForwardRule>(),
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn stop_port_forward_rule(
        &mut self,
        rule: &PortForwardRule,
        connection_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target_conn_id = if !connection_id.trim().is_empty() {
            connection_id.trim()
        } else {
            rule.connection_id.trim()
        };
        if let Some(manager) = port_forward_manager(cx) {
            if target_conn_id.is_empty() {
                manager.stop(&rule.id);
            } else {
                manager.stop_for_rule_on_connection(&rule.id, target_conn_id);
            }
        }
        let key = (rule.id.clone(), target_conn_id.to_owned());
        self.port_forwards.starting.remove(&key);
        self.port_forwards.suggested_ports.remove(&key);
        self.sync_port_forward_ticker(cx);
        let msg = if english() {
            format!("Stopped {}", rule.name)
        } else {
            format!("已停止 {}", rule.name)
        };
        window.push_notification(notice_notification(msg, cx).id::<PortForwardRule>(), cx);
        cx.notify();
    }

    fn delete_port_forward_rule(
        &mut self,
        rule: &PortForwardRule,
        connection_id: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = rule.id.clone();
        if let Some(manager) = port_forward_manager(cx) {
            manager.clear_state(&id);
        }
        self.port_forwards.starting.retain(|(rid, _)| rid != &id);
        self.port_forwards
            .suggested_ports
            .retain(|(rid, _), _| rid != &id);
        self.port_forwards.pending_delete = None;
        if self.persist_port_forwards(|list| list.retain(|item| item.id != id), cx) {
            let dismiss_conn_id = if !rule.is_shared() {
                Some(rule.connection_id.as_str())
            } else {
                connection_id
            };
            if rule.direction == PortForwardDirection::Local
                && let Some(cid) = dismiss_conn_id
                && let Some(entries) = self.port_forwards.detected.get(cid)
                && let Some(index) = entries.services.iter().position(|service| {
                    service.host == rule.remote_host && service.port == rule.remote_port
                })
            {
                self.dismiss_detected_pill(cid, index, cx);
            }
            let msg = if english() {
                format!("Deleted {}", rule.name)
            } else {
                format!("已删除 {}", rule.name)
            };
            window.push_notification(notice_notification(msg, cx).id::<PortForwardRule>(), cx);
            self.sync_port_forward_ticker(cx);
        }
    }

    fn fix_port_conflict_and_start(
        &mut self,
        rule: &PortForwardRule,
        connection_id: &str,
        new_port: u16,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = rule.id.clone();
        let mut updated_rule = None;
        let mut is_remote = false;
        if self.persist_port_forwards(
            |list| {
                if let Some(target) = list.iter_mut().find(|item| item.id == id) {
                    match target.direction {
                        PortForwardDirection::Local => target.local_port = new_port,
                        PortForwardDirection::Remote => {
                            target.remote_port = new_port;
                            is_remote = true;
                        }
                    }
                    updated_rule = Some(target.clone());
                }
            },
            cx,
        ) && let Some(next_rule) = updated_rule
        {
            let msg = if is_remote {
                if english() {
                    format!("Switched to remote port {new_port}")
                } else {
                    format!("已改用远端端口 {new_port}")
                }
            } else if english() {
                format!("Switched to local port {new_port}")
            } else {
                format!("已改用本地端口 {new_port}")
            };
            window.push_notification(notice_notification(msg, cx).id::<PortForwardRule>(), cx);
            self.start_port_forward_rule(next_rule, connection_id, true, window, cx);
        }
    }

    fn map_detected_service(
        &mut self,
        connection: &Connection,
        service: &DetectedService,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(existing) = resolve_rules_for_connection(&self.port_forwards.rules, connection)
            .into_iter()
            .filter(|item| item.overridden_by.is_none())
            .map(|item| item.rule)
            .find(|r| {
                r.direction == PortForwardDirection::Local
                    && r.remote_host == service.host
                    && r.remote_port == service.port
            })
        {
            if self
                .local_port_conflict_for_modal(
                    existing.scope,
                    connection,
                    &existing.group,
                    &existing.local_host,
                    existing.local_port,
                    Some(&existing.id),
                    cx,
                )
                .is_some()
            {
                let msg = if english() {
                    format!("Local port {} is already in use", existing.local_port)
                } else {
                    format!("本地端口 {} 已被占用", existing.local_port)
                };
                window.push_notification(warning_notification(msg, cx).id::<PortForwardRule>(), cx);
                self.open_port_forward_modal_with(
                    connection.clone(),
                    Some(existing),
                    true,
                    window,
                    cx,
                );
                return;
            }
            self.start_port_forward_rule(existing, &connection.id, service.web, window, cx);
            return;
        }

        if let Some(_alt) = self.local_port_conflict_for_modal(
            PortForwardScope::Private,
            connection,
            "",
            "127.0.0.1",
            service.port,
            None,
            cx,
        ) {
            let msg = if english() {
                format!("Local port {} is already in use", service.port)
            } else {
                format!("本地端口 {} 已被占用", service.port)
            };
            window.push_notification(warning_notification(msg, cx).id::<PortForwardRule>(), cx);
            let draft_rule = PortForwardRule {
                id: String::new(),
                scope: PortForwardScope::Private,
                connection_id: connection.id.clone(),
                group: String::new(),
                name: service.suggested_name.clone(),
                direction: PortForwardDirection::Local,
                kind: PortForwardKind::Fixed,
                local_host: "127.0.0.1".into(),
                local_port: service.port,
                remote_host: service.host.clone(),
                remote_port: service.port,
                auto_start: false,
                open_browser: service.web,
            };
            self.open_port_forward_modal_with(
                connection.clone(),
                Some(draft_rule),
                false,
                window,
                cx,
            );
            return;
        }

        let new_rule = PortForwardRule {
            id: format!("pf-{}", Uuid::new_v4()),
            scope: PortForwardScope::Private,
            connection_id: connection.id.clone(),
            group: String::new(),
            name: service.suggested_name.clone(),
            direction: PortForwardDirection::Local,
            kind: PortForwardKind::Fixed,
            local_host: "127.0.0.1".into(),
            local_port: service.port,
            remote_host: service.host.clone(),
            remote_port: service.port,
            auto_start: false,
            open_browser: service.web,
        };
        self.stop_overridden_shared_rules_on_connection(&new_rule, connection, cx);
        let rule_for_save = new_rule.clone();
        if self.persist_port_forwards(|list| list.push(rule_for_save), cx) {
            if self.forwards_visible() {
                self.port_forwards.rules_scroll.request(new_rule.id.clone());
            }
            self.start_port_forward_rule(new_rule, &connection.id, service.web, window, cx);
        }
    }

    fn open_forwarded_url(
        &self,
        local_host: &str,
        local_port: u16,
        window: &mut Window,
        cx: &mut App,
    ) {
        let host = if matches!(
            local_host.trim(),
            "" | "127.0.0.1" | "0.0.0.0" | "::" | "::1"
        ) {
            "localhost"
        } else {
            local_host.trim()
        };
        let url = format!("http://{host}:{local_port}");
        cx.open_url(&url);
        let msg = if english() {
            format!("Opened {url} in browser")
        } else {
            format!("已在浏览器打开 {url}")
        };
        window.push_notification(notice_notification(msg, cx).id::<PortForwardRule>(), cx);
    }

    fn stop_overridden_shared_rules_on_connection(
        &mut self,
        private_rule: &PortForwardRule,
        conn: &Connection,
        cx: &App,
    ) {
        if private_rule.is_shared() {
            return;
        }
        let overridden_ids: Vec<String> = self
            .port_forwards
            .rules
            .iter()
            .filter(|rule| {
                rule.is_shared()
                    && rule.id != private_rule.id
                    && rule.applies_to(conn)
                    && rules_conflict_on_endpoint(private_rule, rule)
            })
            .map(|rule| rule.id.clone())
            .collect();
        if overridden_ids.is_empty() {
            return;
        }
        if let Some(manager) = port_forward_manager(cx) {
            for shared_id in &overridden_ids {
                manager.stop_for_rule_on_connection(shared_id, &conn.id);
            }
        }
        for shared_id in overridden_ids {
            let key = (shared_id, conn.id.clone());
            self.port_forwards.starting.remove(&key);
            self.port_forwards.suggested_ports.remove(&key);
        }
    }

    fn occupied_ports_excluding(&self, except_rule_id: Option<&str>, cx: &App) -> Vec<u16> {
        let mut ports = Vec::new();
        for rule in &self.port_forwards.rules {
            if rule.direction != PortForwardDirection::Local
                || Some(rule.id.as_str()) == except_rule_id
            {
                continue;
            }
            if !ports.contains(&rule.local_port) {
                ports.push(rule.local_port);
            }
        }
        if let Some(manager) = port_forward_manager(cx) {
            for port in manager.occupied_local_ports() {
                if !ports.contains(&port) {
                    ports.push(port);
                }
            }
        }
        ports
    }

    fn occupied_local_ports_for_scope(
        &self,
        scope: PortForwardScope,
        conn: &Connection,
        group: &str,
        except_rule_id: Option<&str>,
        cx: &App,
    ) -> Vec<u16> {
        let mut ports = Vec::new();
        for rule in &self.port_forwards.rules {
            if rule.direction != PortForwardDirection::Local
                || Some(rule.id.as_str()) == except_rule_id
            {
                continue;
            }
            let same_scope = match scope {
                PortForwardScope::Private => !rule.is_shared() && rule.connection_id == conn.id,
                PortForwardScope::Shared => rule.is_shared() && rule.group.trim() == group.trim(),
            };
            if same_scope && !ports.contains(&rule.local_port) {
                ports.push(rule.local_port);
            }
        }
        if let Some(manager) = port_forward_manager(cx) {
            for port in manager.occupied_local_ports() {
                if !ports.contains(&port) {
                    ports.push(port);
                }
            }
        }
        ports
    }

    #[allow(clippy::too_many_arguments)]
    fn local_port_conflict_for_modal(
        &self,
        scope: PortForwardScope,
        conn: &Connection,
        group: &str,
        local_host: &str,
        local_port: u16,
        except_rule_id: Option<&str>,
        cx: &App,
    ) -> Option<u16> {
        if local_port == 0 {
            return None;
        }
        let rule_taken = self.port_forwards.rules.iter().any(|rule| {
            rule.direction == PortForwardDirection::Local
                && Some(rule.id.as_str()) != except_rule_id
                && rule.local_port == local_port
                && bind_hosts_overlap(&rule.local_host, local_host)
                && match scope {
                    PortForwardScope::Private => !rule.is_shared() && rule.connection_id == conn.id,
                    PortForwardScope::Shared => {
                        rule.is_shared() && rule.group.trim() == group.trim()
                    }
                }
        });
        let connections = self
            .app
            .read_with(cx, |app, _| app.saved_ssh_connections())
            .unwrap_or_default();
        let owned_by_rebindable = port_forward_manager(cx).is_some_and(|manager| {
            let self_running = except_rule_id.is_some_and(|id| {
                manager
                    .active_connection_ids_for_rule(id)
                    .into_iter()
                    .any(|cid| {
                        manager.snapshot_for(id, &cid).is_some_and(|snap| {
                            snap.direction == PortForwardDirection::Local
                                && snap.local_port == local_port
                                && bind_hosts_overlap(&snap.local_host, local_host)
                                && matches!(snap.status, PortForwardStatus::Running)
                        })
                    })
            });
            if self_running {
                return true;
            }
            match scope {
                PortForwardScope::Private => self.port_forwards.rules.iter().any(|rule| {
                    rule.is_shared()
                        && Some(rule.id.as_str()) != except_rule_id
                        && rule.applies_to(conn)
                        && rule.direction == PortForwardDirection::Local
                        && rule.local_port == local_port
                        && bind_hosts_overlap(&rule.local_host, local_host)
                        && manager
                            .snapshot_for(&rule.id, &conn.id)
                            .is_some_and(|snap| matches!(snap.status, PortForwardStatus::Running))
                }),
                PortForwardScope::Shared => self.port_forwards.rules.iter().any(|rule| {
                    !rule.is_shared()
                        && Some(rule.id.as_str()) != except_rule_id
                        && rule.direction == PortForwardDirection::Local
                        && rule.local_port == local_port
                        && bind_hosts_overlap(&rule.local_host, local_host)
                        && connections
                            .iter()
                            .any(|c| c.id == rule.connection_id && c.group.trim() == group.trim())
                        && manager
                            .snapshot_for(&rule.id, &rule.connection_id)
                            .is_some_and(|snap| matches!(snap.status, PortForwardStatus::Running))
                }),
            }
        });
        let os_busy = !owned_by_rebindable && !is_local_port_available(local_host, local_port);
        if rule_taken || os_busy {
            let excluded =
                self.occupied_local_ports_for_scope(scope, conn, group, except_rule_id, cx);
            next_free_local_port(local_host, local_port, &excluded)
        } else {
            None
        }
    }

    fn occupied_remote_ports_excluding(
        &self,
        connection_id: &str,
        except_rule_id: Option<&str>,
        cx: &App,
    ) -> Vec<u16> {
        let mut ports = Vec::new();
        let conn = self
            .app
            .read_with(cx, |app, _| app.saved_ssh_connection(connection_id))
            .ok()
            .flatten();
        for rule in &self.port_forwards.rules {
            if rule.direction != PortForwardDirection::Remote
                || Some(rule.id.as_str()) == except_rule_id
            {
                continue;
            }
            let applies = match &conn {
                Some(c) => rule.applies_to(c),
                None => !rule.is_shared() && rule.connection_id == connection_id,
            };
            if !applies {
                continue;
            }
            if !ports.contains(&rule.remote_port) {
                ports.push(rule.remote_port);
            }
        }
        if let Some(manager) = port_forward_manager(cx) {
            for port in manager.occupied_remote_ports_for_connection(connection_id) {
                if !ports.contains(&port) {
                    ports.push(port);
                }
            }
        }
        ports
    }

    fn occupied_remote_ports_for_scope(
        &self,
        scope: PortForwardScope,
        conn: &Connection,
        group: &str,
        except_rule_id: Option<&str>,
        cx: &App,
    ) -> Vec<u16> {
        let mut ports = Vec::new();
        for rule in &self.port_forwards.rules {
            if rule.direction != PortForwardDirection::Remote
                || Some(rule.id.as_str()) == except_rule_id
            {
                continue;
            }
            let same_scope = match scope {
                PortForwardScope::Private => !rule.is_shared() && rule.connection_id == conn.id,
                PortForwardScope::Shared => rule.is_shared() && rule.group.trim() == group.trim(),
            };
            if same_scope && !ports.contains(&rule.remote_port) {
                ports.push(rule.remote_port);
            }
        }
        if scope == PortForwardScope::Private
            && let Some(manager) = port_forward_manager(cx)
        {
            for port in manager.occupied_remote_ports_for_connection(&conn.id) {
                if !ports.contains(&port) {
                    ports.push(port);
                }
            }
        }
        ports
    }

    #[allow(clippy::too_many_arguments)]
    fn remote_port_conflict_for_modal(
        &self,
        scope: PortForwardScope,
        conn: &Connection,
        group: &str,
        remote_host: &str,
        remote_port: u16,
        except_rule_id: Option<&str>,
        cx: &App,
    ) -> Option<u16> {
        if remote_port == 0 {
            return None;
        }
        let rule_taken = self.port_forwards.rules.iter().any(|rule| {
            rule.direction == PortForwardDirection::Remote
                && Some(rule.id.as_str()) != except_rule_id
                && rule.remote_port == remote_port
                && bind_hosts_overlap(&rule.remote_host, remote_host)
                && match scope {
                    PortForwardScope::Private => !rule.is_shared() && rule.connection_id == conn.id,
                    PortForwardScope::Shared => {
                        rule.is_shared() && rule.group.trim() == group.trim()
                    }
                }
        });
        let active_taken = scope == PortForwardScope::Private
            && port_forward_manager(cx).is_some_and(|manager| {
                manager
                    .snapshots_for_connection(&conn.id)
                    .into_iter()
                    .any(|snap| {
                        let is_overridden_shared =
                            self.port_forwards.rules.iter().any(|r| {
                                r.id == snap.rule_id && r.is_shared() && r.applies_to(conn)
                            });
                        !is_overridden_shared
                            && snap.direction == PortForwardDirection::Remote
                            && Some(snap.rule_id.as_str()) != except_rule_id
                            && matches!(
                                snap.status,
                                PortForwardStatus::Running | PortForwardStatus::Starting
                            )
                            && snap.remote_port == remote_port
                            && bind_hosts_overlap(&snap.remote_host, remote_host)
                    })
            });
        if rule_taken || active_taken {
            let excluded =
                self.occupied_remote_ports_for_scope(scope, conn, group, except_rule_id, cx);
            next_free_remote_port(remote_port, &excluded)
        } else {
            None
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn compute_override_notice(
        &self,
        scope: PortForwardScope,
        conn: &Connection,
        group: &str,
        direction: PortForwardDirection,
        local_host: &str,
        local_port: Option<u16>,
        remote_host: &str,
        remote_port: Option<u16>,
        except_rule_id: Option<&str>,
        cx: &App,
    ) -> Option<String> {
        let candidate = PortForwardRule {
            id: except_rule_id.unwrap_or_default().to_owned(),
            scope,
            connection_id: if scope == PortForwardScope::Private {
                conn.id.clone()
            } else {
                String::new()
            },
            group: if scope == PortForwardScope::Shared {
                group.trim().to_owned()
            } else {
                String::new()
            },
            direction,
            local_host: local_host.to_owned(),
            local_port: local_port.unwrap_or(0),
            remote_host: remote_host.to_owned(),
            remote_port: remote_port.unwrap_or(0),
            ..Default::default()
        };
        if (direction == PortForwardDirection::Local && candidate.local_port == 0)
            || (direction == PortForwardDirection::Remote && candidate.remote_port == 0)
        {
            return None;
        }
        match scope {
            PortForwardScope::Private => {
                let shared = self.port_forwards.rules.iter().find(|rule| {
                    rule.is_shared()
                        && Some(rule.id.as_str()) != except_rule_id
                        && rule.applies_to(conn)
                        && rules_conflict_on_endpoint(&candidate, rule)
                })?;
                let shared_name = translate_forward_text(&shared.name);
                let grp = group_display_label(&shared.group);
                Some(if english() {
                    format!("Takes priority over shared rule “{shared_name}” in group “{grp}”")
                } else {
                    format!(
                        "保存后将优先使用此私有规则，覆盖分组「{grp}」中的共享规则「{shared_name}」"
                    )
                })
            }
            PortForwardScope::Shared => {
                let connections = self
                    .app
                    .read_with(cx, |app, _| app.saved_ssh_connections())
                    .unwrap_or_default();
                let mut affected_conns: HashSet<&str> = HashSet::new();
                for rule in &self.port_forwards.rules {
                    if rule.is_shared()
                        || Some(rule.id.as_str()) == except_rule_id
                        || !rules_conflict_on_endpoint(&candidate, rule)
                    {
                        continue;
                    }
                    if connections
                        .iter()
                        .any(|c| c.id == rule.connection_id && c.group.trim() == group.trim())
                    {
                        affected_conns.insert(rule.connection_id.as_str());
                    }
                }
                let count = affected_conns.len();
                if count == 0 {
                    return None;
                }
                Some(if english() {
                    format!(
                        "{count} connection(s) in this group have a private rule on this port and will keep priority"
                    )
                } else {
                    format!(
                        "该分组有 {count} 个连接已配置同端口私有规则，那些连接将优先使用私有规则"
                    )
                })
            }
        }
    }

    fn refresh_modal_port_warning(&mut self, cx: &App) {
        let Some((
            editing_id,
            conn,
            scope,
            selected_group,
            direction,
            kind,
            local_host,
            local_port_raw,
            remote_host,
            remote_port_raw,
        )) = self.port_forwards.modal.as_ref().map(|modal| {
            let lh = {
                let v = modal.local_host.read(cx).value().trim().to_owned();
                if v.is_empty() {
                    "127.0.0.1".to_owned()
                } else {
                    v
                }
            };
            let rh = {
                let v = modal.remote_host.read(cx).value().trim().to_owned();
                if v.is_empty() {
                    "127.0.0.1".to_owned()
                } else {
                    v
                }
            };
            let lp = modal.local_port.read(cx).value().trim().to_owned();
            let rp = modal.remote_port.read(cx).value().trim().to_owned();
            (
                modal.editing_rule_id.clone(),
                modal.connection.clone(),
                modal.scope,
                modal.selected_group.clone(),
                modal.direction,
                modal.kind,
                lh,
                lp,
                rh,
                rp,
            )
        })
        else {
            return;
        };
        let parsed_local = local_port_raw.parse::<u16>().ok().filter(|&p| p >= 1);
        let parsed_remote = remote_port_raw.parse::<u16>().ok().filter(|&p| p >= 1);
        let is_socks = direction == PortForwardDirection::Remote && kind == PortForwardKind::Socks5;
        let warning = match direction {
            PortForwardDirection::Local => {
                if !local_port_raw.is_empty() && parsed_local.is_none() {
                    Some(ModalPortWarning::InvalidLocalPort)
                } else if let Some(port) = parsed_local
                    && let Some(suggested) = self.local_port_conflict_for_modal(
                        scope,
                        &conn,
                        &selected_group,
                        &local_host,
                        port,
                        editing_id.as_deref(),
                        cx,
                    )
                {
                    Some(ModalPortWarning::LocalPortInUse { port, suggested })
                } else if !remote_port_raw.is_empty() && parsed_remote.is_none() {
                    Some(ModalPortWarning::InvalidRemotePort)
                } else {
                    None
                }
            }
            PortForwardDirection::Remote => {
                if is_socks && !is_loopback_forward_host(&remote_host) {
                    Some(ModalPortWarning::InvalidSocksHost)
                } else if !remote_port_raw.is_empty() && parsed_remote.is_none() {
                    Some(ModalPortWarning::InvalidRemotePort)
                } else if let Some(port) = parsed_remote
                    && let Some(suggested) = self.remote_port_conflict_for_modal(
                        scope,
                        &conn,
                        &selected_group,
                        &remote_host,
                        port,
                        editing_id.as_deref(),
                        cx,
                    )
                {
                    Some(ModalPortWarning::RemotePortInUse { port, suggested })
                } else if !local_port_raw.is_empty() && parsed_local.is_none() {
                    Some(ModalPortWarning::InvalidLocalPort)
                } else {
                    None
                }
            }
        };
        let override_notice = self.compute_override_notice(
            scope,
            &conn,
            &selected_group,
            direction,
            &local_host,
            parsed_local,
            &remote_host,
            parsed_remote,
            editing_id.as_deref(),
            cx,
        );
        if let Some(modal) = &mut self.port_forwards.modal {
            modal.port_warning = warning;
            modal.override_notice = override_notice;
        }
    }

    fn open_new_port_forward_modal(
        &mut self,
        connection: Connection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_port_forward_modal_with(connection, None, false, window, cx);
    }

    fn open_edit_port_forward_modal(
        &mut self,
        connection: Connection,
        rule: PortForwardRule,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_port_forward_modal_with(connection, Some(rule), true, window, cx);
    }

    fn open_port_forward_modal_with(
        &mut self,
        connection: Connection,
        seed: Option<PortForwardRule>,
        editing: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.port_forwards.pending_delete = None;
        let editing_rule_id = editing
            .then(|| seed.as_ref().map(|r| r.id.clone()))
            .flatten()
            .filter(|id| !id.is_empty());

        let (
            init_scope,
            init_group,
            init_dir,
            init_kind,
            init_name,
            init_lh,
            init_lp,
            init_rh,
            init_rp,
            auto_start,
            open_browser,
        ) = if let Some(rule) = seed {
            let dir = rule.direction;
            let scope = rule.scope;
            let group = if scope == PortForwardScope::Shared {
                rule.group.trim().to_owned()
            } else {
                connection.group.trim().to_owned()
            };
            (
                scope,
                group,
                dir,
                rule.kind,
                rule.name,
                if rule.local_host.is_empty() {
                    "127.0.0.1".to_owned()
                } else {
                    rule.local_host
                },
                rule.local_port.to_string(),
                if rule.remote_host.is_empty() {
                    "127.0.0.1".to_owned()
                } else {
                    rule.remote_host
                },
                rule.remote_port.to_string(),
                rule.auto_start,
                dir == PortForwardDirection::Local && rule.open_browser,
            )
        } else {
            let default_port = self
                .local_port_conflict_for_modal(
                    PortForwardScope::Private,
                    &connection,
                    "",
                    "127.0.0.1",
                    3000,
                    None,
                    cx,
                )
                .unwrap_or(3000);
            (
                PortForwardScope::Private,
                connection.group.trim().to_owned(),
                PortForwardDirection::Local,
                PortForwardKind::Fixed,
                String::new(),
                "127.0.0.1".to_owned(),
                default_port.to_string(),
                "127.0.0.1".to_owned(),
                "3000".to_owned(),
                false,
                false,
            )
        };

        let name = cx.new(|cx| InputState::new(window, cx).default_value(init_name));
        crate::i18n::placeholder(&name, "例如 Vite dev", window, cx);
        let local_host = cx.new(|cx| InputState::new(window, cx).default_value(init_lh));
        let local_port = cx.new(|cx| InputState::new(window, cx).default_value(init_lp));
        let remote_host = cx.new(|cx| InputState::new(window, cx).default_value(init_rh));
        let remote_port = cx.new(|cx| InputState::new(window, cx).default_value(init_rp));

        for (field, check_port) in [
            (&name, false),
            (&local_host, true),
            (&local_port, true),
            (&remote_host, true),
            (&remote_port, true),
        ] {
            cx.subscribe_in(
                field,
                window,
                move |ws, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => {
                        if let Some(modal) = &mut ws.port_forwards.modal {
                            modal.error = None;
                        }
                        if check_port {
                            ws.refresh_modal_port_warning(cx);
                        }
                        cx.notify();
                    }
                    InputEvent::PressEnter { .. } => {
                        ws.submit_port_forward_modal(window, cx);
                    }
                    _ => {}
                },
            )
            .detach();
        }

        let focus_handle = cx.focus_handle();
        cx.focus_view(&name, window);
        self.port_forwards.modal = Some(PortForwardModal {
            editing_rule_id,
            connection,
            scope: init_scope,
            selected_group: init_group,
            focus_handle,
            direction: init_dir,
            kind: init_kind,
            name,
            local_host,
            local_port,
            remote_host,
            remote_port,
            auto_start,
            open_browser,
            error: None,
            port_warning: None,
            override_notice: None,
        });
        self.refresh_modal_port_warning(cx);
        cx.notify();
    }

    fn close_port_forward_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.port_forwards.modal = None;
        self.focus_active_terminal(window, cx);
        cx.notify();
    }

    fn submit_port_forward_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(modal) = &self.port_forwards.modal else {
            return;
        };
        let editing_id = modal.editing_rule_id.clone();
        let modal_conn = modal.connection.clone();
        let scope = modal.scope;
        let selected_group = modal.selected_group.trim().to_owned();
        let direction = modal.direction;
        let kind = modal.kind;
        let is_socks = direction == PortForwardDirection::Remote && kind == PortForwardKind::Socks5;
        let raw_name = modal.name.read(cx).value().trim().to_owned();
        let local_host = {
            let v = modal.local_host.read(cx).value().trim().to_owned();
            if v.is_empty() {
                "127.0.0.1".to_owned()
            } else {
                v
            }
        };
        let local_port_str = modal.local_port.read(cx).value().trim().to_owned();
        let remote_host = {
            let v = modal.remote_host.read(cx).value().trim().to_owned();
            if v.is_empty() {
                "127.0.0.1".to_owned()
            } else {
                v
            }
        };
        let remote_port_str = modal.remote_port.read(cx).value().trim().to_owned();
        let auto_start = modal.auto_start;
        let open_browser = direction == PortForwardDirection::Local && modal.open_browser;
        let local_port_input = modal.local_port.clone();
        let remote_host_input = modal.remote_host.clone();
        let remote_port_input = modal.remote_port.clone();

        if is_socks && !is_loopback_forward_host(&remote_host) {
            if let Some(modal) = &mut self.port_forwards.modal {
                modal.error =
                    Some("反向 SOCKS5 仅支持服务器回环地址（127.0.0.1 / localhost / ::1）".into());
            }
            cx.focus_view(&remote_host_input, window);
            cx.notify();
            return;
        }
        let local_port = if is_socks {
            0
        } else {
            let Some(local_port) = local_port_str.parse::<u16>().ok().filter(|&p| p >= 1) else {
                if let Some(modal) = &mut self.port_forwards.modal {
                    modal.error = Some("请输入 1–65535 之间的本地端口".into());
                }
                cx.focus_view(&local_port_input, window);
                cx.notify();
                return;
            };
            local_port
        };
        let Some(remote_port) = remote_port_str.parse::<u16>().ok().filter(|&p| p >= 1) else {
            if let Some(modal) = &mut self.port_forwards.modal {
                modal.error = Some("请输入 1–65535 之间的远端端口".into());
            }
            cx.focus_view(&remote_port_input, window);
            cx.notify();
            return;
        };

        match direction {
            PortForwardDirection::Local => {
                if let Some(alt) = self.local_port_conflict_for_modal(
                    scope,
                    &modal_conn,
                    &selected_group,
                    &local_host,
                    local_port,
                    editing_id.as_deref(),
                    cx,
                ) {
                    if let Some(modal) = &mut self.port_forwards.modal {
                        modal.error = Some(format!("本地端口 {local_port} 已被占用"));
                        modal.port_warning = Some(ModalPortWarning::LocalPortInUse {
                            port: local_port,
                            suggested: alt,
                        });
                    }
                    cx.focus_view(&local_port_input, window);
                    cx.notify();
                    return;
                }
            }
            PortForwardDirection::Remote => {
                if let Some(alt) = self.remote_port_conflict_for_modal(
                    scope,
                    &modal_conn,
                    &selected_group,
                    &remote_host,
                    remote_port,
                    editing_id.as_deref(),
                    cx,
                ) {
                    if let Some(modal) = &mut self.port_forwards.modal {
                        modal.error = Some(format!("远端端口 {remote_port} 已被其他规则占用"));
                        modal.port_warning = Some(ModalPortWarning::RemotePortInUse {
                            port: remote_port,
                            suggested: alt,
                        });
                    }
                    cx.focus_view(&remote_port_input, window);
                    cx.notify();
                    return;
                }
            }
        }

        let name = if raw_name.is_empty() {
            if is_socks {
                format!("SOCKS5 :{remote_port}")
            } else {
                match direction {
                    PortForwardDirection::Local => format!("服务 :{remote_port}"),
                    PortForwardDirection::Remote => format!("服务 :{local_port}"),
                }
            }
        } else {
            raw_name
        };

        let rule_id = editing_id
            .clone()
            .unwrap_or_else(|| format!("pf-{}", Uuid::new_v4()));
        let rule = PortForwardRule {
            id: rule_id.clone(),
            scope,
            connection_id: if scope == PortForwardScope::Private {
                modal_conn.id.clone()
            } else {
                String::new()
            },
            group: if scope == PortForwardScope::Shared {
                selected_group
            } else {
                String::new()
            },
            name: name.clone(),
            direction,
            kind: if is_socks {
                PortForwardKind::Socks5
            } else {
                PortForwardKind::Fixed
            },
            local_host: if is_socks {
                "127.0.0.1".to_owned()
            } else {
                local_host
            },
            local_port,
            remote_host,
            remote_port,
            auto_start,
            open_browser,
        };

        let was_editing = editing_id.is_some();
        let previously_active_conns: Vec<String> = if was_editing {
            let mut active = port_forward_manager(cx)
                .map(|mgr| mgr.active_connection_ids_for_rule(&rule.id))
                .unwrap_or_default();
            for (rid, cid) in &self.port_forwards.starting {
                if rid == &rule.id && !active.contains(cid) {
                    active.push(cid.clone());
                }
            }
            active
        } else {
            Vec::new()
        };

        let saved_rule = rule.clone();
        if !self.persist_port_forwards(
            |list| {
                if let Some(existing) = list.iter_mut().find(|item| item.id == saved_rule.id) {
                    *existing = saved_rule;
                } else {
                    list.push(saved_rule);
                }
            },
            cx,
        ) {
            return;
        }

        self.port_forwards
            .suggested_ports
            .retain(|(rid, _), _| rid != &rule.id);
        self.port_forwards.modal = None;

        if self.forwards_visible()
            && self
                .active_target_connection(cx)
                .is_ok_and(|target| rule.applies_to(&target.connection))
        {
            self.port_forwards.rules_scroll.request(rule_id);
        }
        if !rule.is_shared() {
            self.stop_overridden_shared_rules_on_connection(&rule, &modal_conn, cx);
        }

        let mut started_any = false;
        if was_editing {
            if let Some(manager) = port_forward_manager(cx) {
                manager.stop(&rule.id);
            }
            self.port_forwards
                .starting
                .retain(|(rid, _)| rid != &rule.id);
            let connections = self
                .app
                .read_with(cx, |app, _| app.saved_ssh_connections())
                .unwrap_or_default();
            for active_cid in previously_active_conns {
                if let Some(target_conn) = connections.iter().find(|c| c.id == active_cid) {
                    let still_effective =
                        resolve_rules_for_connection(&self.port_forwards.rules, target_conn)
                            .iter()
                            .any(|item| item.rule.id == rule.id && item.overridden_by.is_none());
                    if still_effective {
                        self.start_port_forward_rule(rule.clone(), &active_cid, false, window, cx);
                        started_any = true;
                    }
                }
            }
        } else if rule.auto_start && !modal_conn.id.is_empty() {
            let effective_on_current =
                resolve_rules_for_connection(&self.port_forwards.rules, &modal_conn)
                    .iter()
                    .any(|item| item.rule.id == rule.id && item.overridden_by.is_none());
            if effective_on_current {
                self.start_port_forward_rule(rule, &modal_conn.id, true, window, cx);
                started_any = true;
            }
        }

        if !started_any {
            let msg = if english() {
                format!("Saved {}", translate_forward_text(&name))
            } else {
                format!("已保存 {name}")
            };
            window.push_notification(notice_notification(msg, cx).id::<PortForwardRule>(), cx);
        }
        self.focus_active_terminal(window, cx);
        cx.notify();
    }

    pub(super) fn render_detected_pills(
        &self,
        theme: &KunTheme,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let pane = self.focused_pane_entity()?.read(cx);
        if pane.status != TerminalSessionStatus::Active {
            return None;
        }
        let conn_id = pane.connection_id.as_ref().filter(|id| !id.is_empty())?;
        let entries = self.port_forwards.detected.get(conn_id)?;
        if entries.pills.is_empty() {
            return None;
        }
        let conn = self
            .app
            .read_with(cx, |app, _| app.saved_ssh_connection(conn_id))
            .ok()
            .flatten()?;

        let manager = port_forward_manager(cx);
        let rules = resolve_rules_for_connection(&self.port_forwards.rules, &conn);
        let pills = entries.pills.keys().map(|&index| {
            let service = &entries.services[index];
            let mapped = running_local_rule(&rules, &conn.id, service, manager.as_deref());
            Self::detected_pill(&conn, index, service, mapped, theme, cx)
        });
        Some(
            div()
                .absolute()
                .right(px(16.0))
                .bottom(px(16.0))
                .flex()
                .flex_col()
                .items_end()
                .gap(px(8.0))
                .children(pills)
                .into_any_element(),
        )
    }

    fn detected_pill(
        conn: &Connection,
        index: usize,
        service: &DetectedService,
        mapped_running: Option<&PortForwardRule>,
        theme: &KunTheme,
        cx: &Context<Self>,
    ) -> AnyElement {
        let conn_id = conn.id.clone();

        let body = if let Some(rule) = mapped_running {
            let open_host = rule.local_host.clone();
            let open_port = rule.local_port;
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(status_dot(theme, &PortForwardStatus::Running))
                .child(
                    div()
                        .font_family("monospace")
                        .text_xs()
                        .text_color(theme.text)
                        .child(format!("localhost:{open_port}")),
                )
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.accent_text())
                        .child(tr("打开 ↗")),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        this.open_forwarded_url(&open_host, open_port, window, cx);
                    }),
                )
        } else {
            let conn_map = conn.clone();
            let service_map = service.clone();
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(status_dot(theme, &PortForwardStatus::Running))
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_strong)
                        .child(tr("检测到服务")),
                )
                .child(
                    div()
                        .font_family("monospace")
                        .text_xs()
                        .text_color(theme.text)
                        .child(format!("{}:{}", service.host, service.port)),
                )
                .child(
                    micro_button("pill-map-port", tr("映射到本地"))
                        .h(px(22.0))
                        .px(px(6.0))
                        .ghost()
                        .text_color(theme.accent_text())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.map_detected_service(&conn_map, &service_map, window, cx);
                        })),
                )
        };

        let pill_id = SharedString::from(format!("pf-pill-{conn_id}-{index}"));
        let pill = div()
            .id(pill_id.clone())
            .occlude()
            .px(px(10.0))
            .py(px(6.0))
            .rounded(px(8.0))
            .bg(theme.surface)
            .border_1()
            .border_color(theme.line)
            .flex()
            .items_center()
            .gap(px(6.0))
            .cursor_pointer()
            .hover(|el| el.border_color(theme.primary))
            .child(body)
            .child(
                small_icon_button("pill-dismiss-port", IconName::X, tr("关闭"))
                    .size(px(20.0))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.dismiss_detected_pill(&conn_id, index, cx);
                    })),
            );

        enter_floating_popover_above(pill, pill_id, cx)
    }

    pub(super) fn render_port_forward_panel(
        &self,
        width: f32,
        theme: &KunTheme,
        animate_enter: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let manager = port_forward_manager(cx);
        let (target, conn_strip) = match self.active_target_connection(cx) {
            Ok(ForwardTarget {
                connection: conn,
                is_live,
                choices: list,
            }) => {
                let conn_dot = if is_live {
                    PortForwardStatus::Running
                } else {
                    PortForwardStatus::Stopped
                };
                let conn_name = connection_display_name(&conn);
                let conn_addr = connection_address(&conn);
                let jump_tip = self
                    .app
                    .read_with(cx, |app, _| app.resolved_jump_tooltip(&conn.id))
                    .ok()
                    .flatten();
                let strip = if list.len() > 1 {
                    let live_set: HashSet<String> = list
                        .iter()
                        .filter(|c| self.is_connection_live_in_workspace(&c.id, cx))
                        .map(|c| c.id.clone())
                        .collect();
                    let mut counts_map: HashMap<String, (usize, usize)> = HashMap::new();
                    for conn in &list {
                        let resolved =
                            resolve_rules_for_connection(&self.port_forwards.rules, conn);
                        let total = resolved.len();
                        let running = resolved
                            .iter()
                            .filter(|item| {
                                item.overridden_by.is_none()
                                    && manager
                                        .as_ref()
                                        .and_then(|mgr| mgr.snapshot_for(&item.rule.id, &conn.id))
                                        .is_some_and(|snap| {
                                            snap.status == PortForwardStatus::Running
                                        })
                            })
                            .count();
                        if total > 0 || running > 0 {
                            counts_map.insert(conn.id.clone(), (total, running));
                        }
                    }

                    let trigger_theme = theme.clone();
                    let trigger_dot = conn_dot.clone();
                    let trigger_name = conn_name.clone();
                    let trigger_addr = conn_addr.clone();
                    let trigger_jump = jump_tip.clone();
                    let panel_theme = theme.clone();
                    let ws = cx.weak_entity();
                    let search = self.port_forwards.conn_search.clone();
                    let reset_search = search.clone();
                    let search_focus = search.read(cx).focus_handle(cx);
                    let selected_id = conn.id.clone();
                    let viewport = window.viewport_size();
                    let titlebar = if cfg!(target_os = "macos") && !window.is_fullscreen() {
                        38.0
                    } else {
                        0.0
                    };
                    let top_bound = px(titlebar + 36.0 + 4.0);
                    let bound_h = (viewport.height - top_bound - px(8.0)).max(px(120.0));
                    let list_max_h =
                        (viewport.height - top_bound - px(152.0)).clamp(px(160.0), px(300.0));

                    Popover::new("pf-connection-picker")
                        .mx(px(12.0))
                        .mt(px(10.0))
                        .mb(px(2.0))
                        .flex_shrink_0()
                        .anchor(Anchor::TopLeft)
                        .offset(px(6.0))
                        .boundary(Bounds::new(
                            point(px(0.0), top_bound),
                            size(viewport.width, bound_h),
                        ))
                        .track_focus(&search_focus)
                        .on_open_change(move |open, window, cx| {
                            if !open {
                                reset_search
                                    .update(cx, |input, cx| input.set_value("", window, cx));
                            }
                        })
                        .trigger_with(move |open, _, _| {
                            div()
                                .id("pf-conn-trigger")
                                .test_support()
                                .w_full()
                                .min_h(px(36.0))
                                .px(px(10.0))
                                .py(px(7.0))
                                .rounded(px(8.0))
                                .bg(if open {
                                    trigger_theme.surface_hover
                                } else {
                                    trigger_theme.canvas
                                })
                                .border_1()
                                .border_color(if open {
                                    trigger_theme.primary
                                } else {
                                    trigger_theme.line_soft
                                })
                                .cursor_pointer()
                                .hover(|el| {
                                    el.border_color(trigger_theme.line)
                                        .bg(trigger_theme.surface_hover)
                                })
                                .flex()
                                .items_center()
                                .gap(px(7.0))
                                .child(status_dot(&trigger_theme, &trigger_dot))
                                .child(
                                    div()
                                        .max_w(px(150.0))
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(trigger_theme.text)
                                        .truncate()
                                        .child(trigger_name),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .font_family("monospace")
                                        .text_size(px(11.0))
                                        .text_color(trigger_theme.secondary_text())
                                        .truncate()
                                        .child(trigger_addr),
                                )
                                .when_some(trigger_jump.clone(), |el, tip| {
                                    el.child(
                                        div()
                                            .id("pf-conn-jump-badge")
                                            .size(px(20.0))
                                            .rounded(px(5.0))
                                            .flex_shrink_0()
                                            .bg(trigger_theme.primary_soft)
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .tooltip(move |window, cx| {
                                                Tooltip::new(tip.clone()).build(window, cx)
                                            })
                                            .child(
                                                Icon::new(IconName::CornerDownRight)
                                                    .size(px(12.0))
                                                    .text_color(trigger_theme.accent_text()),
                                            ),
                                    )
                                })
                                .child(
                                    Icon::new(if open {
                                        IconName::ChevronUp
                                    } else {
                                        IconName::ChevronDown
                                    })
                                    .size(px(14.0))
                                    .flex_shrink_0()
                                    .text_color(if open {
                                        trigger_theme.accent_text()
                                    } else {
                                        trigger_theme.secondary_text()
                                    }),
                                )
                                .into_any_element()
                        })
                        .content(move |_, _, cx| {
                            let popover = cx.weak_entity();
                            let query = search.read(cx).value().trim().to_owned();
                            let items = build_connection_picker_items(
                                &list,
                                &live_set,
                                &counts_map,
                                &query,
                            );
                            let total = list.len();
                            let matched = items.len();
                            let clear_search = search.clone();
                            let has_mixed = query.is_empty()
                                && items.iter().any(|item| item.is_live)
                                && items.iter().any(|item| !item.is_live);

                            let mut rows = div()
                                .id("pf-conn-picker-list")
                                .max_h(list_max_h)
                                .overflow_y_scrollbar()
                                .p(px(4.0))
                                .flex()
                                .flex_col()
                                .gap(px(2.0));

                            if items.is_empty() {
                                rows = rows.child(
                                    div()
                                        .py(px(24.0))
                                        .px(px(12.0))
                                        .text_center()
                                        .text_xs()
                                        .text_color(panel_theme.secondary_text())
                                        .child(tr("没有匹配的服务器")),
                                );
                            } else {
                                let mut shown_online = false;
                                let mut shown_other = false;
                                for item in items {
                                    if has_mixed {
                                        if item.is_live && !shown_online {
                                            shown_online = true;
                                            rows = rows.child(
                                                div()
                                                    .px(px(8.0))
                                                    .pt(px(4.0))
                                                    .pb(px(2.0))
                                                    .text_size(px(10.5))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(panel_theme.secondary_text())
                                                    .child(tr("在线连接")),
                                            );
                                        } else if !item.is_live && shown_online && !shown_other {
                                            shown_other = true;
                                            rows = rows.child(
                                                div()
                                                    .px(px(8.0))
                                                    .pt(px(6.0))
                                                    .pb(px(2.0))
                                                    .text_size(px(10.5))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(panel_theme.secondary_text())
                                                    .child(tr("其他服务器")),
                                            );
                                        }
                                    }

                                    let is_selected = item.id == selected_id;
                                    let row_id = item.id.clone();
                                    let pop_click = popover.clone();
                                    let ws_click = ws.clone();
                                    let row_dot = if item.is_live {
                                        PortForwardStatus::Running
                                    } else {
                                        PortForwardStatus::Stopped
                                    };
                                    let count_text = if item.running_count > 0 {
                                        format!("{}/{}", item.running_count, item.rule_count)
                                    } else {
                                        item.rule_count.to_string()
                                    };

                                    rows = rows.child(
                                        div()
                                            .id(SharedString::from(format!(
                                                "pf-conn-opt-{}",
                                                item.id
                                            )))
                                            .test_support()
                                            .px(px(8.0))
                                            .py(px(6.0))
                                            .rounded(px(6.0))
                                            .cursor_pointer()
                                            .flex()
                                            .items_center()
                                            .gap(px(8.0))
                                            .when(is_selected, |el| el.bg(panel_theme.primary_soft))
                                            .when(!is_selected, |el| {
                                                el.hover(|s| s.bg(panel_theme.surface_hover))
                                            })
                                            .child(status_dot(&panel_theme, &row_dot))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .flex()
                                                    .flex_col()
                                                    .gap(px(1.0))
                                                    .child(
                                                        div()
                                                            .min_w_0()
                                                            .truncate()
                                                            .text_xs()
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .text_color(if is_selected {
                                                                panel_theme.accent_text()
                                                            } else {
                                                                panel_theme.text
                                                            })
                                                            .child(item.name),
                                                    )
                                                    .child(
                                                        div()
                                                            .font_family("monospace")
                                                            .text_size(px(10.5))
                                                            .text_color(
                                                                panel_theme.secondary_text(),
                                                            )
                                                            .truncate()
                                                            .child(item.address),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .flex_shrink_0()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(6.0))
                                                    .when(item.rule_count > 0, |el| {
                                                        el.child(
                                                            div()
                                                                .px(px(5.0))
                                                                .py(px(1.0))
                                                                .rounded_full()
                                                                .bg(if item.running_count > 0 {
                                                                    panel_theme.primary_soft
                                                                } else {
                                                                    panel_theme.surface_strong
                                                                })
                                                                .text_size(px(10.0))
                                                                .font_weight(FontWeight::MEDIUM)
                                                                .text_color(
                                                                    if item.running_count > 0 {
                                                                        panel_theme.accent_text()
                                                                    } else {
                                                                        panel_theme.secondary_text()
                                                                    },
                                                                )
                                                                .child(count_text),
                                                        )
                                                    })
                                                    .child(
                                                        div()
                                                            .w(px(14.0))
                                                            .flex()
                                                            .items_center()
                                                            .justify_center()
                                                            .when(is_selected, |el| {
                                                                el.child(
                                                                    Icon::new(IconName::Check)
                                                                        .size(px(13.0))
                                                                        .text_color(
                                                                            panel_theme
                                                                                .accent_text(),
                                                                        ),
                                                                )
                                                            }),
                                                    ),
                                            )
                                            .on_click(move |_, window, cx| {
                                                cx.stop_propagation();
                                                let _ = pop_click
                                                    .update(cx, |pop, cx| pop.dismiss(window, cx));
                                                let _ = ws_click.update(cx, |this, cx| {
                                                    this.port_forwards.local_selection =
                                                        Some(row_id.clone());
                                                    this.port_forwards.pending_delete = None;
                                                    this.sync_port_forward_ticker(cx);
                                                    cx.notify();
                                                });
                                            }),
                                    );
                                }
                            }

                            let footer_text = if query.is_empty() {
                                if english() {
                                    format!("{total} servers")
                                } else {
                                    format!("共 {total} 台服务器")
                                }
                            } else if english() {
                                format!("{matched} of {total} servers")
                            } else {
                                format!("匹配 {matched} / {total} 台服务器")
                            };

                            let panel = div()
                                .id("pf-conn-picker-panel")
                                .occlude()
                                .w(px(width - 24.0))
                                .flex()
                                .flex_col()
                                .overflow_hidden()
                                .rounded(px(10.0))
                                .bg(panel_theme.surface)
                                .text_color(panel_theme.text)
                                .border_1()
                                .border_color(panel_theme.line)
                                .child(
                                    div()
                                        .p(px(8.0))
                                        .flex_shrink_0()
                                        .border_b_1()
                                        .border_color(panel_theme.line_soft)
                                        .child(
                                            div()
                                                .h(px(30.0))
                                                .flex()
                                                .items_center()
                                                .rounded(px(6.0))
                                                .border_1()
                                                .border_color(panel_theme.line)
                                                .bg(panel_theme.canvas)
                                                .child(
                                                    div().pl(px(8.0)).pr(px(4.0)).child(
                                                        Icon::new(IconName::Search)
                                                            .size(px(13.0))
                                                            .text_color(
                                                                panel_theme.secondary_text(),
                                                            ),
                                                    ),
                                                )
                                                .child(
                                                    div().flex_1().min_w_0().child(
                                                        Input::new(&search)
                                                            .small()
                                                            .appearance(false)
                                                            .aria_label(tr("搜索服务器"))
                                                            .text_size(px(12.0))
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(panel_theme.text),
                                                    ),
                                                )
                                                .when(!query.is_empty(), |el| {
                                                    let clear_focus = clear_search.clone();
                                                    el.child(
                                                        div().pr(px(3.0)).child(
                                                            small_icon_button(
                                                                "pf-conn-clear-search",
                                                                IconName::X,
                                                                tr("清除搜索"),
                                                            )
                                                            .on_click(move |_, window, cx| {
                                                                cx.stop_propagation();
                                                                clear_focus.update(
                                                                    cx,
                                                                    |input, cx| {
                                                                        input.set_value(
                                                                            "", window, cx,
                                                                        )
                                                                    },
                                                                );
                                                                let fh = clear_focus
                                                                    .read(cx)
                                                                    .focus_handle(cx);
                                                                window.focus(&fh, cx);
                                                            }),
                                                        ),
                                                    )
                                                }),
                                        ),
                                )
                                .child(rows)
                                .child(
                                    div()
                                        .px(px(10.0))
                                        .py(px(5.0))
                                        .flex_shrink_0()
                                        .bg(panel_theme.canvas)
                                        .border_t_1()
                                        .border_color(panel_theme.line_soft)
                                        .text_size(px(10.5))
                                        .text_color(panel_theme.secondary_text())
                                        .child(footer_text),
                                );

                            enter_floating_popover(panel, "pf-conn-picker-enter", cx)
                        })
                        .into_any_element()
                } else {
                    div()
                        .id("pf-conn-static")
                        .test_support()
                        .flex_shrink_0()
                        .min_h(px(36.0))
                        .mx(px(12.0))
                        .mt(px(10.0))
                        .mb(px(2.0))
                        .px(px(10.0))
                        .py(px(7.0))
                        .rounded(px(8.0))
                        .bg(theme.canvas)
                        .border_1()
                        .border_color(theme.line_soft)
                        .flex()
                        .items_center()
                        .gap(px(7.0))
                        .child(status_dot(theme, &conn_dot))
                        .child(
                            div()
                                .max_w(px(150.0))
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text)
                                .truncate()
                                .child(conn_name),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .font_family("monospace")
                                .text_size(px(11.0))
                                .text_color(theme.secondary_text())
                                .truncate()
                                .child(conn_addr),
                        )
                        .when_some(jump_tip, |el, tip| {
                            el.child(
                                div()
                                    .id("pf-conn-static-jump-badge")
                                    .size(px(20.0))
                                    .rounded(px(5.0))
                                    .flex_shrink_0()
                                    .bg(theme.primary_soft)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .tooltip(move |window, cx| {
                                        Tooltip::new(tip.clone()).build(window, cx)
                                    })
                                    .child(
                                        Icon::new(IconName::CornerDownRight)
                                            .size(px(12.0))
                                            .text_color(theme.accent_text()),
                                    ),
                            )
                        })
                        .into_any_element()
                };
                (Some(conn), strip)
            }
            Err(message) => (
                None,
                div()
                    .flex_shrink_0()
                    .mx(px(12.0))
                    .mt(px(10.0))
                    .mb(px(2.0))
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(8.0))
                    .bg(theme.canvas)
                    .border_1()
                    .border_color(theme.line_soft)
                    .text_xs()
                    .text_color(theme.secondary_text())
                    .child(tr(message))
                    .into_any_element(),
            ),
        };

        let target = target.as_ref();
        let resolved_rules = target
            .map(|conn| resolve_rules_for_connection(&self.port_forwards.rules, conn))
            .unwrap_or_default();
        let detected_entries = target
            .and_then(|conn| self.port_forwards.detected.get(&conn.id))
            .map(|entries| entries.services.as_slice())
            .unwrap_or_default();

        let rule_count = resolved_rules.len();

        let detected_section = (!detected_entries.is_empty()).then(|| {
            let conn = target.cloned();
            div()
                .flex_shrink_0()
                // Keep room for the rules and their actions on short windows.
                .max_h(gpui_kit::relative(0.30))
                .px(px(12.0))
                .pt(px(10.0))
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_size(px(11.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.secondary_text())
                                .child(tr("检测到的服务")),
                        )
                        .child(count_badge(theme, detected_entries.len())),
                )
                .child(
                    div()
                        .id("pf-detected-scroll")
                        .min_h_0()
                        .max_h(px(156.0))
                        .overflow_y_scrollbar()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .children(detected_entries.iter().enumerate().map(|(idx, service)| {
                            let mapped_rule = conn.as_ref().and_then(|target_conn| {
                                running_local_rule(
                                    &resolved_rules,
                                    &target_conn.id,
                                    service,
                                    manager.as_deref(),
                                )
                            });
                            if let Some(rule) = mapped_rule {
                                let open_host = rule.local_host.clone();
                                let open_port = rule.local_port;
                                div()
                            .p(px(10.0))
                            .rounded(px(8.0))
                            .bg(theme.primary_soft.opacity(0.65))
                            .border_1()
                            .border_color(theme.primary.opacity(0.30))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.0))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(7.0))
                                            .child(status_dot(theme, &PortForwardStatus::Running))
                                            .child(
                                                div()
                                                    .font_family("monospace")
                                                    .text_xs()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(theme.text)
                                                    .truncate()
                                                    .child(format!("localhost:{open_port}")),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(4.0))
                                            .min_w_0()
                                            .text_size(px(11.0))
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .truncate()
                                                    .text_color(theme.secondary_text())
                                                    .child(if english() {
                                                        format!(
                                                            "Local {open_port} → Remote {}:{} ·",
                                                            service.host, service.port
                                                        )
                                                    } else {
                                                        format!(
                                                            "本地 {open_port} → 远端 {}:{} ·",
                                                            service.host, service.port
                                                        )
                                                    }),
                                            )
                                            .child(
                                                div()
                                                    .flex_shrink_0()
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(theme.accent_text())
                                                    .child(if english() {
                                                        "Running"
                                                    } else {
                                                        "运行中"
                                                    }),
                                            ),
                                    ),
                            )
                            .child(
                                soft_primary_button(
                                    SharedString::from(format!("pf-detected-open-{idx}")),
                                    tr("打开 ↗"),
                                    theme,
                                )
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_forwarded_url(&open_host, open_port, window, cx);
                                })),
                            )
                            .into_any_element()
                            } else {
                                let conn_clone = conn.clone();
                                let service_clone = service.clone();
                                div()
                                    .p(px(10.0))
                                    .rounded(px(8.0))
                                    .bg(theme.canvas)
                                    .border_1()
                                    .border_color(theme.line)
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(10.0))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .gap(px(4.0))
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(7.0))
                                                    .child(status_dot(
                                                        theme,
                                                        &PortForwardStatus::Running,
                                                    ))
                                                    .child(
                                                        div()
                                                            .font_family("monospace")
                                                            .text_xs()
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .flex()
                                                            .items_center()
                                                            .child(
                                                                div().text_color(theme.text).child(
                                                                    format!("{}:", service.host),
                                                                ),
                                                            )
                                                            .child(
                                                                div()
                                                                    .text_color(theme.accent_text())
                                                                    .child(
                                                                        service.port.to_string(),
                                                                    ),
                                                            ),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(11.0))
                                                    .text_color(theme.secondary_text())
                                                    .truncate()
                                                    .child(format!(
                                                        "{} · {}",
                                                        service.url,
                                                        tr("来自终端输出")
                                                    )),
                                            ),
                                    )
                                    .child(
                                        soft_primary_button(
                                            SharedString::from(format!("pf-detected-map-{idx}")),
                                            tr("映射"),
                                            theme,
                                        )
                                        .disabled(conn_clone.is_none())
                                        .on_click(
                                            cx.listener(move |this, _, window, cx| {
                                                if let Some(conn) = &conn_clone {
                                                    this.map_detected_service(
                                                        conn,
                                                        &service_clone,
                                                        window,
                                                        cx,
                                                    );
                                                }
                                            }),
                                        ),
                                    )
                                    .into_any_element()
                            }
                        })),
                )
        });

        let new_rule_conn = target.cloned();

        let panel = div()
            .id("port-forward-workspace")
            .w(px(width))
            .h_full()
            .min_h_0()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .bg(theme.surface)
            .child(
                div()
                    .h(px(44.0))
                    .flex_shrink_0()
                    .pl(px(14.0))
                    .pr(px(10.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .border_b_1()
                    .border_color(theme.line_soft)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                Icon::new(IconName::ArrowLeftRight)
                                    .size(px(15.0))
                                    .text_color(theme.accent_text()),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text)
                                    .child(tr("端口转发")),
                            )
                            .child(count_badge(theme, rule_count)),
                    )
                    .child(
                        icon_button("pf-close-drawer", IconName::X, tr("关闭")).on_click(
                            cx.listener(|this, _, window, cx| {
                                this.set_drawer(None, window, cx);
                            }),
                        ),
                    ),
            )
            .child(conn_strip)
            .children(detected_section)
            .child(
                div()
                    .flex_shrink_0()
                    .px(px(12.0))
                    .pt(px(12.0))
                    .pb(px(8.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.secondary_text())
                            .child(tr("转发规则")),
                    )
                    .child(
                        soft_primary_button("pf-new-rule", tr("+ 新建"), theme)
                            .disabled(new_rule_conn.is_none())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if let Some(conn) = &new_rule_conn {
                                    this.open_new_port_forward_modal(conn.clone(), window, cx);
                                }
                            })),
                    ),
            )
            .child(
                self.port_forwards.rules_scroll.viewport(
                    "pf-rules-scroll",
                    div()
                        .px(px(12.0))
                        .pt(px(2.0))
                        .pb(px(16.0))
                        .flex()
                        .flex_col()
                        .when(target.is_some() && resolved_rules.is_empty(), |el| {
                            el.child(
                            div()
                                .py(px(26.0))
                                .px(px(14.0))
                                .rounded(px(8.0))
                                .bg(theme.canvas.opacity(0.55))
                                .border_1()
                                .border_color(theme.line_soft)
                                .flex()
                                .flex_col()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .size(px(36.0))
                                        .rounded(px(9.0))
                                        .bg(theme.surface_strong)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(
                                            Icon::new(IconName::ArrowLeftRight)
                                                .size(px(18.0))
                                                .text_color(theme.secondary_text()),
                                        ),
                                )
                                .child(
                                    div()
                                        .mt(px(2.0))
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.muted_strong)
                                        .child(tr("还没有转发规则")),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(theme.secondary_text())
                                        .text_center()
                                        .child(tr(
                                            "点击「+ 新建」添加规则，或在终端启动服务后自动识别",
                                        )),
                                ),
                        )
                        })
                        .children(resolved_rules.into_iter().map(|resolved| {
                            let target_conn = target.cloned();
                            let target_conn_id = target_conn
                                .as_ref()
                                .map(|c| c.id.as_str())
                                .unwrap_or_default();
                            let rule = resolved.rule;
                            let overridden_by = resolved.overridden_by;
                            let snap = if overridden_by.is_some() {
                                None
                            } else {
                                manager
                                    .as_ref()
                                    .and_then(|mgr| mgr.snapshot_for(&rule.id, target_conn_id))
                            };
                            let key = (rule.id.clone(), target_conn_id.to_owned());
                            let status = if overridden_by.is_some() {
                                PortForwardStatus::Stopped
                            } else if self.port_forwards.starting.contains(&key) {
                                PortForwardStatus::Starting
                            } else {
                                snap.as_ref()
                                    .map(|s| s.status.clone())
                                    .unwrap_or(PortForwardStatus::Stopped)
                            };
                            let alt_port = match &status {
                                PortForwardStatus::Error {
                                    port_in_use: true, ..
                                } => self.port_forwards.suggested_ports.get(&key).copied(),
                                _ => None,
                            };
                            self.render_rule_card(
                                rule,
                                target_conn,
                                overridden_by,
                                status,
                                snap,
                                alt_port,
                                theme,
                                cx,
                            )
                        })),
                ),
            );

        if animate_enter {
            enter_panel(panel, "port-forward-panel-enter", cx)
        } else {
            panel.into_any_element()
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_rule_card(
        &self,
        rule: PortForwardRule,
        conn: Option<Connection>,
        overridden_by: Option<String>,
        status: PortForwardStatus,
        snap: Option<PortForwardSnapshot>,
        alt_port: Option<u16>,
        theme: &KunTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let overridden = overridden_by.is_some();
        let running = !overridden && matches!(status, PortForwardStatus::Running);
        let starting = !overridden && matches!(status, PortForwardStatus::Starting);
        let is_error = !overridden && matches!(status, PortForwardStatus::Error { .. });
        let show_start = !overridden
            && (matches!(status, PortForwardStatus::Stopped)
                || matches!(
                    status,
                    PortForwardStatus::Error {
                        port_in_use: false,
                        ..
                    }
                ));
        let confirming_delete = self.port_forwards.pending_delete.as_deref() == Some(&rule.id);

        let is_socks =
            rule.direction == PortForwardDirection::Remote && rule.kind == PortForwardKind::Socks5;
        let target_conn_id = conn
            .as_ref()
            .map(|c| c.id.clone())
            .unwrap_or_else(|| rule.connection_id.clone());
        let rule_id = rule.id.clone();
        let display_name = translate_forward_text(&rule.name);
        let open_host = rule.local_host.clone();
        let open_port = rule.local_port;
        let stop_rule = rule.clone();
        let stop_conn_id = target_conn_id.clone();
        let start_rule = rule.clone();
        let start_conn_id = target_conn_id.clone();
        let (copy_addr, copy_label) = if is_socks {
            (
                socks_proxy_command(&rule.remote_host, rule.remote_port),
                if english() {
                    "Copy proxy command"
                } else {
                    "复制代理命令"
                },
            )
        } else {
            match rule.direction {
                PortForwardDirection::Local => (
                    format!("{}:{}", rule.local_host, rule.local_port),
                    tr("复制本地地址"),
                ),
                PortForwardDirection::Remote => (
                    format!("{}:{}", rule.remote_host, rule.remote_port),
                    tr("复制远端地址"),
                ),
            }
        };
        let edit_rule = rule.clone();
        let restart_rule = rule.clone();
        let restart_conn_id = target_conn_id.clone();
        let delete_rule_id = rule.id.clone();
        let confirm_rule = rule.clone();
        let confirm_conn_id = conn.as_ref().map(|c| c.id.clone());
        let fix_rule = rule.clone();
        let fix_conn_id = target_conn_id.clone();
        let workspace = cx.weak_entity();

        let scope_badge: AnyElement = match rule.scope {
            PortForwardScope::Private => div()
                .flex_shrink_0()
                .px(px(5.0))
                .py(px(1.0))
                .rounded(px(4.0))
                .bg(theme.surface_strong)
                .text_size(px(10.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.secondary_text())
                .child(tr("私有"))
                .into_any_element(),
            PortForwardScope::Shared => {
                let grp = group_display_label(&rule.group);
                let shared_label = if english() {
                    format!("Shared · {grp}")
                } else {
                    format!("共享 · {grp}")
                };
                div()
                    .flex_shrink_0()
                    .max_w(px(148.0))
                    .px(px(5.0))
                    .py(px(1.0))
                    .rounded(px(4.0))
                    .bg(theme.primary_soft)
                    .border_1()
                    .border_color(theme.primary.opacity(0.22))
                    .flex()
                    .items_center()
                    .gap(px(3.0))
                    .text_size(px(10.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.accent_text())
                    .child(
                        Icon::new(IconName::Layers)
                            .size(px(10.0))
                            .flex_shrink_0()
                            .text_color(theme.accent_text()),
                    )
                    .child(div().min_w_0().truncate().child(shared_label))
                    .into_any_element()
            }
        };

        let mut running_warning: Option<String> = None;
        let status_primary: AnyElement = if overridden {
            div()
                .min_w_0()
                .truncate()
                .text_size(px(11.0))
                .text_color(theme.secondary_text())
                .child(tr("已被私有规则覆盖"))
                .into_any_element()
        } else {
            match &status {
                PortForwardStatus::Running => {
                    let (secs, up, down, warning) = snap
                        .map(|s| (s.elapsed_secs, s.bytes_up, s.bytes_down, s.warning))
                        .unwrap_or((0, 0, 0, None));
                    running_warning = warning;
                    let en = english();
                    div()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .text_size(px(11.0))
                        .child(
                            div()
                                .flex_shrink_0()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.accent_text())
                                .child(if en { "Running" } else { "运行中" }),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_color(theme.secondary_text())
                                .child("·"),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_color(theme.secondary_text())
                                .child(format_uptime(secs, en)),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_color(theme.secondary_text())
                                .child("·"),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .font_family("monospace")
                                .text_color(theme.secondary_text())
                                .child(format!("↑{} ↓{}", format_bytes(up), format_bytes(down))),
                        )
                        .into_any_element()
                }
                PortForwardStatus::Starting => div()
                    .text_size(px(11.0))
                    .text_color(theme.warning_text())
                    .child(tr("正在启动…"))
                    .into_any_element(),
                PortForwardStatus::Stopped => div()
                    .text_size(px(11.0))
                    .text_color(theme.secondary_text())
                    .child(tr("未启动"))
                    .into_any_element(),
                PortForwardStatus::Error { message, .. } => {
                    let translated = translate_forward_text(message);
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(6.0))
                        .text_size(px(11.0))
                        .text_color(theme.warning_text())
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .child(
                                    Icon::new(IconName::TriangleAlert)
                                        .size(px(12.0))
                                        .text_color(theme.warning_text()),
                                )
                                .child(translated),
                        )
                        .when_some(alt_port, |el, next_port| {
                            let label = if english() {
                                format!("Use {next_port}")
                            } else {
                                format!("改用 {next_port}")
                            };
                            let fix_cid = fix_conn_id.clone();
                            el.child(
                                micro_button(
                                    SharedString::from(format!("pf-fix-{}", rule_id)),
                                    label,
                                )
                                .h(px(20.0))
                                .px(px(6.0))
                                .rounded(px(4.0))
                                .bg(theme.warning_soft)
                                .text_color(theme.warning_text())
                                .on_click(cx.listener(
                                    move |this, _, window, cx| {
                                        this.fix_port_conflict_and_start(
                                            &fix_rule, &fix_cid, next_port, window, cx,
                                        );
                                    },
                                )),
                            )
                        })
                        .into_any_element()
                }
            }
        };

        let status_line = div()
            .mt(px(5.0))
            .flex()
            .flex_col()
            .gap(px(5.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(div().flex_1().min_w_0().child(status_primary))
                    .child(scope_badge),
            )
            .when_some(running_warning, |el, warn| {
                el.child(
                    div()
                        .px(px(7.0))
                        .py(px(4.0))
                        .rounded(px(5.0))
                        .bg(theme.warning_soft)
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .text_size(px(11.0))
                        .text_color(theme.warning_text())
                        .child(
                            Icon::new(IconName::TriangleAlert)
                                .size(px(11.5))
                                .flex_shrink_0()
                                .text_color(theme.warning_text()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(translate_forward_text(&warn)),
                        ),
                )
            });

        let menu_theme = theme.clone();
        let trigger_theme = theme.clone();
        let rule_id_trigger = rule.id.clone();
        let rule_id_menu = rule.id.clone();
        let menu = Popover::new(SharedString::from(format!("pf-menu-popover-{}", rule.id)))
            .anchor(Anchor::TopRight)
            .offset(px(4.0))
            .trigger_with(move |open, _, _| {
                small_icon_button(
                    SharedString::from(format!("pf-menu-{rule_id_trigger}")),
                    IconName::Ellipsis,
                    tr("更多"),
                )
                .text_color(trigger_theme.secondary_text())
                .tint(trigger_theme.surface_hover, trigger_theme.text)
                .selected(open)
                .when(open, |btn| {
                    btn.bg(trigger_theme.surface_hover)
                        .text_color(trigger_theme.text)
                })
                .into_any_element()
            })
            .content(move |_, _, cx| {
                let popover = cx.weak_entity();
                let pop_copy = popover.clone();
                let pop_edit = popover.clone();
                let pop_restart = popover.clone();
                let pop_delete = popover.clone();
                let ws_copy = workspace.clone();
                let ws_edit = workspace.clone();
                let ws_restart = workspace.clone();
                let ws_delete = workspace.clone();
                let copy_text = copy_addr.clone();
                let edit_rule = edit_rule.clone();
                let edit_conn = conn.clone();
                let restart_rule = restart_rule.clone();
                let restart_cid = restart_conn_id.clone();
                let del_id = delete_rule_id.clone();

                let edit_item = rule_menu_item(
                    SharedString::from(format!("pf-menu-edit-{rule_id_menu}")),
                    IconName::Pencil,
                    tr("编辑"),
                    false,
                    edit_conn.is_none(),
                    &menu_theme,
                )
                .when_some(edit_conn, |el, edit_conn| {
                    el.on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        let _ = pop_edit.update(cx, |pop, cx| pop.dismiss(window, cx));
                        let _ = ws_edit.update(cx, |this, cx| {
                            this.open_edit_port_forward_modal(
                                edit_conn.clone(),
                                edit_rule.clone(),
                                window,
                                cx,
                            );
                        });
                    })
                });

                let menu_card = div()
                    .id(SharedString::from(format!("pf-menu-card-{rule_id_menu}")))
                    .occlude()
                    .w(px(if english() { 164.0 } else { 134.0 }))
                    .p(px(4.0))
                    .rounded(px(8.0))
                    .bg(menu_theme.surface)
                    .border_1()
                    .border_color(menu_theme.line)
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        rule_menu_item(
                            SharedString::from(format!("pf-menu-copy-{rule_id_menu}")),
                            IconName::Copy,
                            copy_label,
                            false,
                            false,
                            &menu_theme,
                        )
                        .on_click(move |_, window, cx| {
                            cx.stop_propagation();
                            let _ = pop_copy.update(cx, |pop, cx| pop.dismiss(window, cx));
                            let _ = ws_copy.update(cx, |_, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(copy_text.clone()));
                                let msg = if english() {
                                    format!("Copied {copy_text}")
                                } else {
                                    format!("已复制 {copy_text}")
                                };
                                window.push_notification(
                                    notice_notification(msg, cx).id::<PortForwardRule>(),
                                    cx,
                                );
                            });
                        }),
                    )
                    .child(edit_item)
                    .child(
                        rule_menu_item(
                            SharedString::from(format!("pf-menu-restart-{rule_id_menu}")),
                            IconName::RotateCw,
                            tr("重启"),
                            false,
                            overridden,
                            &menu_theme,
                        )
                        .when(!overridden, |el| {
                            el.on_click(move |_, window, cx| {
                                cx.stop_propagation();
                                let _ = pop_restart.update(cx, |pop, cx| pop.dismiss(window, cx));
                                let _ = ws_restart.update(cx, |this, cx| {
                                    this.start_port_forward_rule(
                                        restart_rule.clone(),
                                        &restart_cid,
                                        false,
                                        window,
                                        cx,
                                    );
                                });
                            })
                        }),
                    )
                    .child(
                        div()
                            .my(px(2.0))
                            .mx(px(6.0))
                            .h(px(1.0))
                            .bg(menu_theme.line_soft),
                    )
                    .child(
                        rule_menu_item(
                            SharedString::from(format!("pf-menu-del-{rule_id_menu}")),
                            IconName::Trash,
                            tr("删除"),
                            true,
                            false,
                            &menu_theme,
                        )
                        .test_support()
                        .on_click(move |_, window, cx| {
                            cx.stop_propagation();
                            let _ = pop_delete.update(cx, |pop, cx| pop.dismiss(window, cx));
                            let _ = ws_delete.update(cx, |this, cx| {
                                this.port_forwards.rules_scroll.request(del_id.clone());
                                this.port_forwards.pending_delete = Some(del_id.clone());
                                cx.notify();
                            });
                        }),
                    );

                enter_floating_popover(
                    menu_card,
                    SharedString::from(format!("pf-menu-enter-{rule_id_menu}")),
                    cx,
                )
            });

        let card =
            div()
                .id(SharedString::from(format!("pf-rule-{}", rule.id)))
                .mb(px(8.0))
                .p(px(10.0))
                .rounded(px(8.0))
                .bg(if overridden {
                    theme.canvas.opacity(0.62)
                } else {
                    theme.canvas
                })
                .border_1()
                .border_color(if is_error {
                    theme.danger.opacity(0.4)
                } else {
                    theme.line_soft
                })
                .when(overridden, |el| el.opacity(0.72))
                .hover(|el| {
                    el.border_color(if is_error {
                        theme.danger.opacity(0.6)
                    } else {
                        theme.line
                    })
                })
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .min_h(px(24.0))
                        .child(status_dot(theme, &status))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.text)
                                        .child(display_name.clone()),
                                )
                                .child({
                                    let (dir_label, dir_bg, dir_fg) = if is_socks {
                                        ("SOCKS5", theme.primary_soft, theme.accent_text())
                                    } else {
                                        match rule.direction {
                                            PortForwardDirection::Local => (
                                                if english() { "Local" } else { "本地" },
                                                theme.surface_strong,
                                                theme.secondary_text(),
                                            ),
                                            PortForwardDirection::Remote => (
                                                tr("远端"),
                                                theme.primary_soft,
                                                theme.accent_text(),
                                            ),
                                        }
                                    };
                                    div()
                                        .flex_shrink_0()
                                        .px(px(5.0))
                                        .py(px(1.0))
                                        .rounded(px(4.0))
                                        .bg(dir_bg)
                                        .text_size(px(10.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(dir_fg)
                                        .child(dir_label)
                                }),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .gap(px(2.0))
                                .when(
                                    running
                                        && rule.open_browser
                                        && rule.direction == PortForwardDirection::Local,
                                    |el| {
                                        el.child(
                                            micro_button(
                                                SharedString::from(format!("pf-open-{}", rule.id)),
                                                tr("打开 ↗"),
                                            )
                                            .h(px(22.0))
                                            .px(px(6.0))
                                            .ghost()
                                            .text_color(theme.accent_text())
                                            .on_click(
                                                cx.listener(move |this, _, window, cx| {
                                                    this.open_forwarded_url(
                                                        &open_host, open_port, window, cx,
                                                    );
                                                }),
                                            ),
                                        )
                                    },
                                )
                                .when(running, |el| {
                                    el.child(
                                        small_icon_button(
                                            SharedString::from(format!("pf-stop-{}", rule.id)),
                                            IconName::CircleStop,
                                            tr("停止"),
                                        )
                                        .text_color(theme.secondary_text())
                                        .tint(theme.danger_soft, theme.error_text())
                                        .on_click(
                                            cx.listener(move |this, _, window, cx| {
                                                this.stop_port_forward_rule(
                                                    &stop_rule,
                                                    &stop_conn_id,
                                                    window,
                                                    cx,
                                                );
                                            }),
                                        ),
                                    )
                                })
                                .when(starting, |el| {
                                    el.child(
                                        div()
                                            .size(px(24.0))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(
                                                Spinner::new()
                                                    .with_size(px(12.0))
                                                    .color(theme.warning_text()),
                                            ),
                                    )
                                })
                                .when(overridden, |el| {
                                    el.child(
                                        small_icon_button(
                                            SharedString::from(format!(
                                                "pf-start-disabled-{}",
                                                rule.id
                                            )),
                                            IconName::CirclePlay,
                                            tr("已被私有规则覆盖"),
                                        )
                                        .text_color(theme.secondary_text())
                                        .disabled(true),
                                    )
                                })
                                .when(show_start, |el| {
                                    el.child(
                                        small_icon_button(
                                            SharedString::from(format!("pf-start-{}", rule.id)),
                                            IconName::CirclePlay,
                                            tr("启动"),
                                        )
                                        .text_color(theme.accent_text())
                                        .tint(theme.primary_soft, theme.primary)
                                        .on_click(
                                            cx.listener(move |this, _, window, cx| {
                                                this.start_port_forward_rule(
                                                    start_rule.clone(),
                                                    &start_conn_id,
                                                    true,
                                                    window,
                                                    cx,
                                                );
                                            }),
                                        ),
                                    )
                                })
                                .child(menu),
                        ),
                )
                .child(if is_socks {
                    div()
                        .mt(px(5.0))
                        .font_family("monospace")
                        .text_size(px(11.0))
                        .truncate()
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.muted_strong)
                                .child(format_forward_host_port(
                                    &rule.remote_host,
                                    rule.remote_port,
                                )),
                        )
                        .child(div().text_color(theme.secondary_text()).child("→"))
                        .child(
                            div()
                                .text_color(theme.secondary_text())
                                .child(if english() {
                                    "This device's network"
                                } else {
                                    "本机网络"
                                }),
                        )
                } else {
                    div()
                        .mt(px(5.0))
                        .font_family("monospace")
                        .text_size(px(11.0))
                        .truncate()
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .child(div().text_color(theme.secondary_text()).child(
                            match rule.direction {
                                PortForwardDirection::Local => {
                                    if english() {
                                        "Local"
                                    } else {
                                        "本地"
                                    }
                                }
                                PortForwardDirection::Remote => tr("远端"),
                            },
                        ))
                        .child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.muted_strong)
                                .child(match rule.direction {
                                    PortForwardDirection::Local => {
                                        format!("{}:{}", rule.local_host, rule.local_port)
                                    }
                                    PortForwardDirection::Remote => {
                                        format!("{}:{}", rule.remote_host, rule.remote_port)
                                    }
                                }),
                        )
                        .child(div().text_color(theme.secondary_text()).child("→"))
                        .child(div().text_color(theme.secondary_text()).child(
                            match rule.direction {
                                PortForwardDirection::Local => tr("远端"),
                                PortForwardDirection::Remote => {
                                    if english() {
                                        "Local"
                                    } else {
                                        "本地"
                                    }
                                }
                            },
                        ))
                        .child(div().text_color(theme.secondary_text()).child(
                            match rule.direction {
                                PortForwardDirection::Local => {
                                    format!("{}:{}", rule.remote_host, rule.remote_port)
                                }
                                PortForwardDirection::Remote => {
                                    format!("{}:{}", rule.local_host, rule.local_port)
                                }
                            },
                        ))
                })
                .child(status_line);

        let confirm_msg = if confirm_rule.is_shared() {
            let grp = group_display_label(&confirm_rule.group);
            if english() {
                format!(
                    "Delete shared rule “{display_name}”? It will be removed from all connections in group “{grp}”."
                )
            } else {
                format!("确定删除共享规则「{display_name}」？分组「{grp}」下的所有连接将同步移除。")
            }
        } else if english() {
            format!("Delete forward rule “{display_name}”?")
        } else {
            format!("确定删除转发规则「{display_name}」？")
        };

        let del_confirm_id = SharedString::from(format!("pf-del-confirm-{}", confirm_rule.id));
        div()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .child(if confirming_delete {
                card.into_any_element()
            } else {
                self.port_forwards.rules_scroll.reveal(&rule.id, card)
            })
            .when(confirming_delete, |el| {
                let confirmation = enter_feedback(
                    div()
                        .mb(px(8.0))
                        .p(px(9.0))
                        .rounded(px(7.0))
                        .bg(theme.danger_soft)
                        .border_1()
                        .border_color(theme.error_text().opacity(0.35))
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex()
                                .items_start()
                                .gap(px(6.0))
                                .child(
                                    Icon::new(IconName::TriangleAlert)
                                        .size(px(14.0))
                                        .flex_shrink_0()
                                        .text_color(theme.error_text()),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_xs()
                                        .text_color(theme.text)
                                        .child(confirm_msg),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_end()
                                .gap(px(6.0))
                                .child(
                                    micro_button(
                                        SharedString::from(format!(
                                            "pf-cancel-del-{}",
                                            confirm_rule.id
                                        )),
                                        tr("取消"),
                                    )
                                    .on_click(cx.listener(
                                        |this, _, _, cx| {
                                            this.port_forwards.rules_scroll.restore();
                                            this.port_forwards.pending_delete = None;
                                            cx.notify();
                                        },
                                    )),
                                )
                                .child(
                                    micro_button(
                                        SharedString::from(format!(
                                            "pf-confirm-del-{}",
                                            confirm_rule.id
                                        )),
                                        tr("删除"),
                                    )
                                    .danger()
                                    .on_click(cx.listener(
                                        move |this, _, window, cx| {
                                            this.delete_port_forward_rule(
                                                &confirm_rule,
                                                confirm_conn_id.as_deref(),
                                                window,
                                                cx,
                                            );
                                        },
                                    )),
                                ),
                        ),
                    del_confirm_id,
                    cx,
                );
                el.child(
                    self.port_forwards
                        .rules_scroll
                        .reveal(&rule.id, confirmation),
                )
            })
            .into_any_element()
    }

    pub(crate) fn port_forward_modal_open(&self) -> bool {
        self.port_forwards.modal.is_some()
    }

    pub(crate) fn render_port_forward_modal(
        &self,
        workspace: WeakEntity<Self>,
        connections: &[Connection],
        explicit_groups: &[String],
        theme: &KunTheme,
        cx: &App,
    ) -> Option<AnyElement> {
        let modal = self.port_forwards.modal.as_ref()?;
        let editing = modal.editing_rule_id.is_some();
        let title = if editing {
            tr("编辑端口转发")
        } else {
            tr("新建端口转发")
        };

        let local_host = {
            let v = modal.local_host.read(cx).value().trim().to_owned();
            if v.is_empty() {
                "127.0.0.1".to_owned()
            } else {
                v
            }
        };
        let remote_host = {
            let v = modal.remote_host.read(cx).value().trim().to_owned();
            if v.is_empty() {
                "127.0.0.1".to_owned()
            } else {
                v
            }
        };
        let is_remote = modal.direction == PortForwardDirection::Remote;
        let is_socks = is_remote && modal.kind == PortForwardKind::Socks5;
        let is_shared = modal.scope == PortForwardScope::Shared;
        let inline_warn: Option<(String, Option<(u16, bool)>)> = if let Some(err) = &modal.error {
            let alt = match modal.port_warning {
                Some(ModalPortWarning::LocalPortInUse { suggested, .. }) => {
                    Some((suggested, false))
                }
                Some(ModalPortWarning::RemotePortInUse { suggested, .. }) => {
                    Some((suggested, true))
                }
                _ => None,
            };
            Some((translate_forward_text(err), alt))
        } else {
            match modal.port_warning {
                Some(ModalPortWarning::InvalidLocalPort) => {
                    Some((tr("请输入 1–65535 之间的本地端口").to_owned(), None))
                }
                Some(ModalPortWarning::InvalidRemotePort) => {
                    Some((tr("请输入 1–65535 之间的远端端口").to_owned(), None))
                }
                Some(ModalPortWarning::InvalidSocksHost) => Some((
                    if english() {
                        "Reverse SOCKS5 only supports server loopback addresses (127.0.0.1 / localhost / ::1)".to_owned()
                    } else {
                        "反向 SOCKS5 仅支持服务器回环地址（127.0.0.1 / localhost / ::1）".to_owned()
                    },
                    None,
                )),
                Some(ModalPortWarning::LocalPortInUse { port, suggested }) => {
                    let msg = if english() {
                        format!("Local port {port} is already in use")
                    } else {
                        format!("本地端口 {port} 已被占用")
                    };
                    Some((msg, Some((suggested, false))))
                }
                Some(ModalPortWarning::RemotePortInUse { port, suggested }) => {
                    let msg = if english() {
                        format!("Remote port {port} is already used by another rule")
                    } else {
                        format!("远端端口 {port} 已被其他规则占用")
                    };
                    Some((msg, Some((suggested, true))))
                }
                None => None,
            }
        };
        let override_notice = if inline_warn.is_none() {
            modal.override_notice.clone()
        } else {
            None
        };

        let label_w = if english() { 68.0 } else { 48.0 };
        let indent_w = label_w + 10.0;
        let control_w = 480.0 - 36.0 - indent_w;
        let modal_conn_live = self.is_connection_live_in_workspace(&modal.connection.id, cx);
        let available_groups =
            collect_ssh_groups(connections, explicit_groups, Some(&modal.selected_group));
        let selected_group_key = modal.selected_group.trim().to_owned();
        let selected_group_count = available_groups
            .iter()
            .find(|(g, _)| g == &selected_group_key)
            .map(|(_, count)| *count)
            .unwrap_or(0);
        let selected_group_label = group_display_label(&selected_group_key);

        let is_loopback = matches!(local_host.as_str(), "127.0.0.1" | "localhost" | "::1");
        let has_modal_conn = !modal.connection.id.is_empty();
        let will_start_immediately = !editing
            && modal.auto_start
            && has_modal_conn
            && (!is_shared || modal.connection.group.trim() == selected_group_key);
        let save_label = if will_start_immediately {
            tr("创建并启动")
        } else {
            tr("保存")
        };

        let ws_close_bg = workspace.clone();
        let ws_close_esc = workspace.clone();
        let ws_close_x = workspace.clone();
        let ws_close_cancel = workspace.clone();
        let ws_scope_private = workspace.clone();
        let ws_scope_shared = workspace.clone();
        let ws_group_select = workspace.clone();
        let ws_dir_local = workspace.clone();
        let ws_dir_remote = workspace.clone();
        let ws_dir_socks = workspace.clone();
        let ws_socks_refresh = workspace.clone();
        let ws_fix = workspace.clone();
        let ws_auto = workspace.clone();
        let ws_browser = workspace.clone();
        let ws_submit = workspace.clone();
        let local_port_entity = modal.local_port.clone();
        let remote_host_entity = modal.remote_host.clone();
        let socks_port_input = modal.remote_port.clone();
        let remote_port_entity = modal.remote_port.clone();

        let local_row = modal_field(
            theme,
            if english() { "Local" } else { "本地" },
            label_w,
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(5.0))
                .child(
                    div().flex_1().min_w_0().child(
                        Input::new(&modal.local_host)
                            .small()
                            .font_family("monospace")
                            .aria_label(tr("本地主机")),
                    ),
                )
                .child(
                    div()
                        .font_family("monospace")
                        .text_xs()
                        .text_color(theme.secondary_text())
                        .child(":"),
                )
                .child(
                    div().w(px(86.0)).child(
                        Input::new(&modal.local_port)
                            .small()
                            .font_family("monospace")
                            .aria_label(tr("本地端口")),
                    ),
                ),
        );
        let remote_row = modal_field(
            theme,
            if is_socks {
                if english() {
                    "Server"
                } else {
                    "服务器监听"
                }
            } else {
                tr("远端")
            },
            label_w,
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(5.0))
                .child(
                    div().flex_1().min_w_0().child(
                        Input::new(&modal.remote_host)
                            .small()
                            .font_family("monospace")
                            .aria_label(if is_socks {
                                if english() {
                                    "Server listen address"
                                } else {
                                    "服务器监听地址"
                                }
                            } else {
                                tr("远端主机")
                            }),
                    ),
                )
                .child(
                    div()
                        .font_family("monospace")
                        .text_xs()
                        .text_color(theme.secondary_text())
                        .child(":"),
                )
                .child(
                    div().w(px(86.0)).child(
                        Input::new(&modal.remote_port)
                            .small()
                            .font_family("monospace")
                            .aria_label(if is_socks {
                                if english() {
                                    "Server listen port"
                                } else {
                                    "服务器监听端口"
                                }
                            } else {
                                tr("远端端口")
                            }),
                    ),
                ),
        );

        let dialog = div()
            .id("port-forward-dialog")
            .role(Role::Dialog)
            .aria_label(title)
            .w(px(480.0))
            .max_w_full()
            .max_h_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(theme.surface)
            .border_1()
            .border_color(theme.line)
            .rounded(px(12.0))
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .capture_key_down(move |event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    let _ = ws_close_esc.update(cx, |this, cx| {
                        this.close_port_forward_modal(window, cx);
                    });
                }
            })
            .child(
                div()
                    .h(px(48.0))
                    .pl(px(18.0))
                    .pr(px(14.0))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_between()
                    .border_b_1()
                    .border_color(theme.line_soft)
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text)
                            .child(title),
                    )
                    .child(icon_button("pf-modal-close", IconName::X, tr("关闭")).on_click(
                        move |_, window, cx| {
                            let _ = ws_close_x.update(cx, |this, cx| {
                                this.close_port_forward_modal(window, cx);
                            });
                        },
                    )),
            )
            .child(
                div()
                    .id("pf-modal-fields")
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .px(px(18.0))
                    .pt(px(16.0))
                    .pb(px(6.0))
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(modal_field(
                        theme,
                        tr("规则域"),
                        label_w,
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                toggle_button(
                                    "pf-scope-private",
                                    tr("私有"),
                                    !is_shared,
                                    theme,
                                )
                                .flex_1()
                                .disabled(!has_modal_conn)
                                .on_click(move |_, _, cx| {
                                    let _ = ws_scope_private.update(cx, |this, cx| {
                                        if let Some(modal) = &mut this.port_forwards.modal {
                                            modal.scope = PortForwardScope::Private;
                                            modal.error = None;
                                        }
                                        this.refresh_modal_port_warning(cx);
                                        cx.notify();
                                    });
                                }),
                            )
                            .child(
                                toggle_button(
                                    "pf-scope-shared",
                                    tr("共享"),
                                    is_shared,
                                    theme,
                                )
                                .flex_1()
                                .on_click(move |_, _, cx| {
                                    let _ = ws_scope_shared.update(cx, |this, cx| {
                                        if let Some(modal) = &mut this.port_forwards.modal {
                                            modal.scope = PortForwardScope::Shared;
                                            modal.error = None;
                                        }
                                        this.refresh_modal_port_warning(cx);
                                        cx.notify();
                                    });
                                }),
                            ),
                    ))
                    .child(if !is_shared {
                        modal_field(
                            theme,
                            if english() { "Connection" } else { "连接" },
                            label_w,
                            div()
                                .flex_1()
                                .min_w_0()
                                .px(px(9.0))
                                .py(px(6.0))
                                .rounded(px(6.0))
                                .bg(theme.canvas)
                                .border_1()
                                .border_color(theme.line_soft)
                                .flex()
                                .items_center()
                                .gap(px(7.0))
                                .child(status_dot(
                                    theme,
                                    if modal_conn_live {
                                        &PortForwardStatus::Running
                                    } else {
                                        &PortForwardStatus::Stopped
                                    },
                                ))
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.text)
                                        .truncate()
                                        .child(connection_display_name(&modal.connection)),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .font_family("monospace")
                                        .text_size(px(11.0))
                                        .text_color(theme.secondary_text())
                                        .truncate()
                                        .child(connection_address(&modal.connection)),
                                ),
                        )
                    } else {
                        let trigger_theme = theme.clone();
                        let panel_theme = theme.clone();
                        let trigger_label = selected_group_label.clone();
                        let trigger_count = selected_group_count;
                        let groups_list = available_groups.clone();
                        let current_key = selected_group_key.clone();
                        modal_field(
                            theme,
                            tr("分组"),
                            label_w,
                            Popover::new("pf-modal-group-picker")
                                .flex_1()
                                .min_w_0()
                                .anchor(Anchor::TopLeft)
                                .offset(px(4.0))
                                .trigger_with(move |open, _, _| {
                                    let count_text = if english() {
                                        format!("{trigger_count} conn(s)")
                                    } else {
                                        format!("{trigger_count} 个连接")
                                    };
                                    div()
                                        .id("pf-modal-group-trigger")
                                        .w_full()
                                        .min_h(px(30.0))
                                        .px(px(9.0))
                                        .py(px(5.0))
                                        .rounded(px(6.0))
                                        .bg(if open {
                                            trigger_theme.surface_hover
                                        } else {
                                            trigger_theme.canvas
                                        })
                                        .border_1()
                                        .border_color(if open {
                                            trigger_theme.primary
                                        } else {
                                            trigger_theme.line
                                        })
                                        .cursor_pointer()
                                        .hover(|el| el.border_color(trigger_theme.primary))
                                        .flex()
                                        .items_center()
                                        .gap(px(7.0))
                                        .child(
                                            Icon::new(IconName::Layers)
                                                .size(px(13.0))
                                                .flex_shrink_0()
                                                .text_color(trigger_theme.accent_text()),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .text_xs()
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(trigger_theme.text)
                                                .child(trigger_label.clone()),
                                        )
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .text_size(px(11.0))
                                                .text_color(trigger_theme.secondary_text())
                                                .child(count_text),
                                        )
                                        .child(
                                            Icon::new(if open {
                                                IconName::ChevronUp
                                            } else {
                                                IconName::ChevronDown
                                            })
                                            .size(px(13.0))
                                            .flex_shrink_0()
                                            .text_color(trigger_theme.secondary_text()),
                                        )
                                        .into_any_element()
                                })
                                .content(move |_, _, cx| {
                                    let popover = cx.weak_entity();
                                    let mut rows = div()
                                        .id("pf-modal-group-list")
                                        .max_h(px(210.0))
                                        .overflow_y_scrollbar()
                                        .p(px(4.0))
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.0));
                                    for (idx, (grp_key, count)) in groups_list.iter().enumerate() {
                                        let is_selected = grp_key == &current_key;
                                        let label = group_display_label(grp_key);
                                        let count_str = if english() {
                                            format!("{count} conn(s)")
                                        } else {
                                            format!("{count} 个连接")
                                        };
                                        let next_group = grp_key.clone();
                                        let pop_click = popover.clone();
                                        let ws_click = ws_group_select.clone();
                                        rows = rows.child(
                                            div()
                                                .id(SharedString::from(format!(
                                                    "pf-modal-group-opt-{idx}"
                                                )))
                                                .px(px(8.0))
                                                .py(px(6.0))
                                                .rounded(px(5.0))
                                                .cursor_pointer()
                                                .flex()
                                                .items_center()
                                                .gap(px(8.0))
                                                .when(is_selected, |el| {
                                                    el.bg(panel_theme.primary_soft)
                                                })
                                                .when(!is_selected, |el| {
                                                    el.hover(|s| s.bg(panel_theme.surface_hover))
                                                })
                                                .child(
                                                    Icon::new(IconName::Layers)
                                                        .size(px(12.5))
                                                        .flex_shrink_0()
                                                        .text_color(if is_selected {
                                                            panel_theme.accent_text()
                                                        } else {
                                                            panel_theme.secondary_text()
                                                        }),
                                                )
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .truncate()
                                                        .text_xs()
                                                        .font_weight(if is_selected {
                                                            FontWeight::SEMIBOLD
                                                        } else {
                                                            FontWeight::NORMAL
                                                        })
                                                        .text_color(if is_selected {
                                                            panel_theme.accent_text()
                                                        } else {
                                                            panel_theme.text
                                                        })
                                                        .child(label),
                                                )
                                                .child(
                                                    div()
                                                        .flex_shrink_0()
                                                        .text_size(px(10.5))
                                                        .text_color(panel_theme.secondary_text())
                                                        .child(count_str),
                                                )
                                                .child(
                                                    div()
                                                        .w(px(14.0))
                                                        .flex()
                                                        .items_center()
                                                        .justify_center()
                                                        .when(is_selected, |el| {
                                                            el.child(
                                                                Icon::new(IconName::Check)
                                                                    .size(px(12.5))
                                                                    .text_color(
                                                                        panel_theme.accent_text(),
                                                                    ),
                                                            )
                                                        }),
                                                )
                                                .on_click(move |_, window, cx| {
                                                    cx.stop_propagation();
                                                    let _ = pop_click.update(cx, |pop, cx| {
                                                        pop.dismiss(window, cx)
                                                    });
                                                    let _ = ws_click.update(cx, |this, cx| {
                                                        if let Some(modal) =
                                                            &mut this.port_forwards.modal
                                                        {
                                                            modal.selected_group =
                                                                next_group.clone();
                                                            modal.error = None;
                                                        }
                                                        this.refresh_modal_port_warning(cx);
                                                        cx.notify();
                                                    });
                                                }),
                                        );
                                    }

                                    let panel = div()
                                        .id("pf-modal-group-panel")
                                        .occlude()
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation();
                                        })
                                        .w(px(control_w))
                                        .rounded(px(8.0))
                                        .bg(panel_theme.surface)
                                        .border_1()
                                        .border_color(panel_theme.line)
                                        .child(rows);
                                    enter_floating_popover(
                                        panel,
                                        "pf-modal-group-panel-enter",
                                        cx,
                                    )
                                }),
                        )
                    })
                    .when(is_shared, |el| {
                        let scope_hint = if editing {
                            if english() {
                                format!(
                                    "Changes apply to all connections in group “{selected_group_label}”. Private rules take priority on port conflicts."
                                )
                            } else {
                                format!(
                                    "修改将同步影响分组「{selected_group_label}」下的所有连接；端口冲突时优先使用私有规则。"
                                )
                            }
                        } else {
                            tr("应用于该分组下所有连接；若与私有规则端口冲突，优先使用私有规则。")
                                .to_owned()
                        };
                        el.child(
                            div()
                                .pl(px(indent_w))
                                .mt(px(-6.0))
                                .text_size(px(11.0))
                                .text_color(theme.secondary_text())
                                .child(scope_hint),
                        )
                    })
                    .child(modal_field(
                        theme,
                        tr("方向"),
                        label_w,
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                toggle_button(
                                    "pf-dir-local",
                                    tr("本地转发 (-L)"),
                                    !is_remote,
                                    theme,
                                )
                                .flex_1()
                                .on_click(move |_, _, cx| {
                                    let _ = ws_dir_local.update(cx, |this, cx| {
                                        if let Some(modal) = &mut this.port_forwards.modal {
                                            modal.direction = PortForwardDirection::Local;
                                            modal.kind = PortForwardKind::Fixed;
                                            modal.error = None;
                                        }
                                        this.refresh_modal_port_warning(cx);
                                        cx.notify();
                                    });
                                }),
                            )
                            .child(
                                toggle_button(
                                    "pf-dir-remote",
                                    tr("远端转发 (-R)"),
                                    is_remote && !is_socks,
                                    theme,
                                )
                                .flex_1()
                                .on_click(move |_, _, cx| {
                                    let _ = ws_dir_remote.update(cx, |this, cx| {
                                        if let Some(modal) = &mut this.port_forwards.modal {
                                            modal.direction = PortForwardDirection::Remote;
                                            modal.kind = PortForwardKind::Fixed;
                                            modal.open_browser = false;
                                            modal.error = None;
                                        }
                                        this.refresh_modal_port_warning(cx);
                                        cx.notify();
                                    });
                                }),
                            )
                            .child(
                                toggle_button(
                                    "pf-dir-socks",
                                    if english() { "Reverse SOCKS5" } else { "反向 SOCKS5" },
                                    is_socks,
                                    theme,
                                )
                                .flex_1()
                                .on_click(move |_, window, cx| {
                                    let _ = ws_dir_socks.update(cx, |this, cx| {
                                        if let Some(modal) = &mut this.port_forwards.modal {
                                            modal.direction = PortForwardDirection::Remote;
                                            modal.kind = PortForwardKind::Socks5;
                                            modal.open_browser = false;
                                            modal.error = None;
                                        }
                                        cx.notify();
                                    });
                                    let _ = remote_host_entity.update(cx, |input, cx| {
                                        if !is_loopback_forward_host(&input.value()) {
                                            input.set_value("127.0.0.1", window, cx);
                                        }
                                    });
                                    let _ = socks_port_input.update(cx, |input, cx| {
                                        let value = input.value().trim().to_owned();
                                        if value.is_empty() || value == "0" || value == "3000" {
                                            input.set_value("1080", window, cx);
                                        }
                                    });
                                    let _ = ws_socks_refresh.update(cx, |this, cx| {
                                        this.refresh_modal_port_warning(cx);
                                        cx.notify();
                                    });
                                }),
                            ),
                    ))
                    .child(
                        div()
                            .pl(px(indent_w))
                            .mt(px(-6.0))
                            .text_size(px(11.0))
                            .text_color(theme.secondary_text())
                            .child(if is_socks {
                                if english() {
                                    "Server apps → tunneled through this device's network"
                                } else {
                                    "服务器上的程序 → 经隧道使用本机网络"
                                }
                            } else if is_remote {
                                tr("本地服务 → 远端访问")
                            } else {
                                tr("远端服务 → 本地访问")
                            }),
                    )
                    .child(modal_field(
                        theme,
                        tr("名称"),
                        label_w,
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&modal.name).small().aria_label(tr("名称"))),
                    ))
                    .map(|el| {
                        if is_socks {
                            el.child(remote_row).child(
                                div()
                                    .pl(px(indent_w))
                                    .mt(px(-4.0))
                                    .text_size(px(11.0))
                                    .text_color(theme.secondary_text())
                                    .child(if english() {
                                        "Only TCP CONNECT is supported. Programs on the server can use this SOCKS5 endpoint to reach targets through this device."
                                    } else {
                                        "仅支持 TCP CONNECT。服务器上的程序可通过此 SOCKS5 入口经本机网络访问目标。"
                                    }),
                            )
                        } else if is_remote {
                            el.child(remote_row).child(local_row)
                        } else {
                            el.child(local_row).child(remote_row)
                        }
                    })
                    .when_some(override_notice, |el, msg| {
                        el.child(
                            div()
                                .ml(px(indent_w))
                                .mt(px(-4.0))
                                .px(px(8.0))
                                .py(px(6.0))
                                .rounded(px(6.0))
                                .bg(theme.primary_soft)
                                .text_xs()
                                .text_color(theme.accent_text())
                                .flex()
                                .items_center()
                                .gap(px(7.0))
                                .child(
                                    Icon::new(IconName::Info)
                                        .size(px(13.0))
                                        .flex_shrink_0()
                                        .text_color(theme.accent_text()),
                                )
                                .child(div().flex_1().min_w_0().child(msg)),
                        )
                    })
                    .child(
                        div().pl(px(indent_w)).child(
                            modal_checkbox(
                                "pf-auto-start",
                                tr("连接建立后自动启动"),
                                modal.auto_start,
                                theme,
                            )
                            .on_change(move |value, _, _, cx| {
                                let _ = ws_auto.update(cx, |this, cx| {
                                    if let Some(modal) = &mut this.port_forwards.modal {
                                        modal.auto_start = value == CheckboxState::Checked;
                                        cx.notify();
                                    }
                                });
                            }),
                        ),
                    )
                    .when(!is_remote, |el| {
                        el.child(
                            div().pl(px(indent_w)).child(
                                modal_checkbox(
                                    "pf-open-browser",
                                    tr("启动后打开浏览器"),
                                    modal.open_browser,
                                    theme,
                                )
                                .on_change(move |value, _, _, cx| {
                                    let _ = ws_browser.update(cx, |this, cx| {
                                        if let Some(modal) = &mut this.port_forwards.modal {
                                            modal.open_browser = value == CheckboxState::Checked;
                                            cx.notify();
                                        }
                                    });
                                }),
                            ),
                        )
                    })
                    .child(if is_socks {
                        let socks_port = modal
                            .remote_port
                            .read(cx)
                            .value()
                            .trim()
                            .parse::<u16>()
                            .ok()
                            .filter(|&port| port >= 1)
                            .unwrap_or(1080);
                        let socks_command = socks_proxy_command(&remote_host, socks_port);
                        div()
                            .pl(px(indent_w))
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .text_size(px(11.0))
                            .text_color(theme.secondary_text())
                            .child(if english() {
                                "Programs on the server can use this SOCKS5 endpoint to reach targets through this device. Only TCP CONNECT is supported."
                            } else {
                                "服务器上的程序可通过此 SOCKS5 入口经本机网络访问目标（仅 TCP CONNECT）。"
                            })
                            .child(
                                div()
                                    .font_family("monospace")
                                    .text_color(theme.text)
                                    .child(socks_command),
                            )
                            .child(
                                div()
                                    .text_color(theme.warning_text())
                                    .child(if english() {
                                        "While running, processes on the server that can reach this loopback port may use this device's network access."
                                    } else {
                                        "运行期间，服务器上可访问此回环端口的进程可借用本机网络访问本机可达的地址。"
                                    }),
                            )
                    } else if is_remote {
                        let remote_loopback =
                            matches!(remote_host.as_str(), "127.0.0.1" | "localhost" | "::1");
                        div()
                            .pl(px(indent_w))
                            .text_size(px(11.0))
                            .text_color(if remote_loopback {
                                theme.secondary_text()
                            } else {
                                theme.warning_text()
                            })
                            .child(if remote_loopback {
                                tr("远端绑定 127.0.0.1 时仅服务器本机可访问；如需公网或局域网访问请填 0.0.0.0 并在服务器 sshd 开启 GatewayPorts。")
                            } else {
                                tr("远端绑定非 127.0.0.1 地址需服务器 sshd 开启 GatewayPorts（否则仍仅限服务器本机），且可能对外暴露你的本地服务。")
                            })
                    } else {
                        div()
                            .pl(px(indent_w))
                            .text_size(px(11.0))
                            .text_color(if is_loopback {
                                theme.secondary_text()
                            } else {
                                theme.warning_text()
                            })
                            .child(if is_loopback {
                                tr("仅本机可访问。本地绑定 127.0.0.1 时，局域网内其他设备不会连接到此端口。")
                            } else {
                                tr("注意：绑定非 127.0.0.1 地址可能会向局域网内其他设备暴露端口。")
                            })
                    }),
            )
            // Keep validation and the suggested port action above the fixed footer.
            .when_some(inline_warn, |el, (msg, alt)| {
                el.child(
                    div()
                        .flex_shrink_0()
                        .mx(px(18.0))
                        .mt(px(6.0))
                        .px(px(8.0))
                        .py(px(6.0))
                        .rounded(px(6.0))
                        .bg(theme.warning_soft)
                        .text_xs()
                        .text_color(theme.warning_text())
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            Icon::new(IconName::TriangleAlert)
                                .size(px(13.0))
                                .flex_shrink_0()
                                .text_color(theme.warning_text()),
                        )
                        .child(div().flex_1().min_w_0().child(msg))
                        .when_some(alt, |el, (next_port, targets_remote)| {
                            let fix_label = if english() {
                                format!("Use {next_port}")
                            } else {
                                format!("改用 {next_port}")
                            };
                            let fix_input = if targets_remote {
                                remote_port_entity.clone()
                            } else {
                                local_port_entity.clone()
                            };
                            el.child(
                                micro_button("pf-modal-fix-port", fix_label)
                                    .h(px(22.0))
                                    .px(px(7.0))
                                    .bg(theme.surface)
                                    .text_color(theme.warning_text())
                                    .on_click(move |_, window, cx| {
                                        fix_input.update(cx, |input, cx| {
                                            input.set_value(
                                                next_port.to_string(),
                                                window,
                                                cx,
                                            );
                                        });
                                        let _ = ws_fix.update(cx, |this, cx| {
                                            if let Some(modal) = &mut this.port_forwards.modal {
                                                modal.error = None;
                                            }
                                            this.refresh_modal_port_warning(cx);
                                            cx.focus_view(&fix_input, window);
                                            cx.notify();
                                        });
                                    }),
                            )
                        }),
                )
            })
            .child(
                div()
                    .px(px(18.0))
                    .pt(px(14.0))
                    .pb(px(16.0))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(8.0))
                    .child(
                        action_button("pf-modal-cancel", tr("取消"))
                            .h(px(30.0))
                            .on_click(move |_, window, cx| {
                                let _ = ws_close_cancel.update(cx, |this, cx| {
                                    this.close_port_forward_modal(window, cx);
                                });
                            }),
                    )
                    .child(
                        action_button("pf-modal-submit", save_label)
                            .h(px(30.0))
                            .primary()
                            .on_click(move |_, window, cx| {
                                let _ = ws_submit.update(cx, |this, cx| {
                                    this.submit_port_forward_modal(window, cx);
                                });
                            }),
                    ),
            )
            .focus_trap("port-forward-dialog-focus", &modal.focus_handle);

        Some(
            div()
                .id("port-forward-overlay")
                .absolute()
                .inset_0()
                .occlude()
                .bg(theme.overlay)
                .p(px(20.0))
                .flex()
                .items_center()
                .justify_center()
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    let _ = ws_close_bg.update(cx, |this, cx| {
                        this.close_port_forward_modal(window, cx);
                    });
                })
                .child(enter_dialog(dialog, cx))
                .map(|el| enter_backdrop(el, "port-forward-overlay-enter", cx)),
        )
    }
}

fn running_local_rule<'a>(
    rules: &'a [ResolvedConnectionRule],
    conn_id: &str,
    service: &DetectedService,
    manager: Option<&PortForwardManager>,
) -> Option<&'a PortForwardRule> {
    let manager = manager?;
    rules.iter().find_map(|item| {
        let rule = &item.rule;
        (item.overridden_by.is_none()
            && rule.direction == PortForwardDirection::Local
            && rule.remote_host == service.host
            && rule.remote_port == service.port
            && manager
                .snapshot_for(&rule.id, conn_id)
                .is_some_and(|snap| snap.status == PortForwardStatus::Running))
        .then_some(rule)
    })
}

fn port_forward_manager(cx: &App) -> Option<std::sync::Arc<PortForwardManager>> {
    cx.try_global::<DesktopRuntime>()
        .map(|rt| rt.port_forwards.clone())
}

fn rule_menu_item(
    id: impl Into<gpui_kit::ElementId>,
    icon: IconName,
    label: &'static str,
    danger: bool,
    disabled: bool,
    theme: &KunTheme,
) -> Stateful<Div> {
    let text_color = if danger {
        theme.error_text()
    } else {
        theme.text
    };
    let icon_color = if danger {
        theme.error_text()
    } else {
        theme.secondary_text()
    };
    let hover_bg = if danger {
        theme.danger_soft
    } else {
        theme.surface_hover
    };
    div()
        .id(id)
        .h(px(26.0))
        .px(px(8.0))
        .rounded(px(5.0))
        .flex()
        .items_center()
        .gap(px(7.0))
        .text_size(px(12.0))
        .line_height(px(16.0))
        .text_color(text_color)
        .when(disabled, |el| el.opacity(0.45))
        .when(!disabled, |el| {
            el.cursor_pointer().hover(move |s| s.bg(hover_bg))
        })
        .child(
            Icon::new(icon)
                .size(px(13.0))
                .flex_shrink_0()
                .text_color(icon_color),
        )
        .child(div().flex_1().min_w_0().truncate().child(label))
}

fn status_dot(theme: &KunTheme, status: &PortForwardStatus) -> gpui_kit::Div {
    let dot = div().size(px(7.0)).rounded_full();
    let (ring, dot) = match status {
        PortForwardStatus::Running => (
            Some(theme.accent_text().opacity(0.16)),
            dot.bg(theme.accent_text()),
        ),
        PortForwardStatus::Starting => (None, dot.bg(theme.warning)),
        PortForwardStatus::Error { .. } => (Some(theme.danger.opacity(0.16)), dot.bg(theme.danger)),
        PortForwardStatus::Stopped => (None, dot.border_1().border_color(theme.secondary_text())),
    };
    div()
        .size(px(13.0))
        .flex_shrink_0()
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .when_some(ring, |el, color| el.bg(color))
        .child(dot)
}

fn count_badge(theme: &KunTheme, count: usize) -> gpui_kit::Div {
    div()
        .px(px(6.0))
        .py(px(1.0))
        .rounded_full()
        .bg(theme.surface_strong)
        .border_1()
        .border_color(theme.line_soft)
        .text_size(px(10.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.secondary_text())
        .child(count.to_string())
}

fn soft_primary_button(
    id: impl Into<gpui_kit::ElementId>,
    label: impl Into<SharedString>,
    theme: &KunTheme,
) -> crate::views::controls::Button {
    compact_button(id, label)
        .h(px(26.0))
        .px(px(9.0))
        .rounded(px(5.0))
        .border_1()
        .border_color(theme.primary.opacity(0.32))
        .bg(theme.primary_soft)
        .text_color(theme.accent_text())
}

fn modal_field(
    theme: &KunTheme,
    label: &'static str,
    label_w: f32,
    control: impl IntoElement,
) -> gpui_kit::Div {
    div()
        .min_h(px(30.0))
        .flex()
        .items_center()
        .gap(px(10.0))
        .child(
            div()
                .w(px(label_w))
                .flex_shrink_0()
                .text_xs()
                .text_color(theme.secondary_text())
                .child(label),
        )
        .child(control)
}

fn modal_checkbox(
    id: impl Into<gpui_kit::ElementId>,
    label: &'static str,
    checked: bool,
    theme: &KunTheme,
) -> Checkbox {
    let state = if checked {
        CheckboxState::Checked
    } else {
        CheckboxState::Unchecked
    };
    Checkbox::new(id)
        .state(state)
        .flex()
        .items_center()
        .gap(px(8.0))
        .cursor_pointer()
        .child(
            div()
                .size(px(14.0))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(3.0))
                .border_1()
                .border_color(if checked { theme.primary } else { theme.muted })
                .bg(if checked { theme.primary } else { theme.canvas })
                .when(checked, |el| {
                    el.child(
                        Icon::new(IconName::Check)
                            .size(px(11.0))
                            .text_color(theme.text_inverse),
                    )
                }),
        )
        .child(div().text_xs().text_color(theme.muted_strong).child(label))
}

fn translate_forward_text(text: &str) -> String {
    if !english() {
        return text.to_owned();
    }
    if let Some(rest) = text.strip_prefix("本地端口 ")
        && let Some(port) = rest.strip_suffix(" 被占用")
    {
        return format!("Local port {port} is already in use");
    }
    if let Some(rest) = text.strip_prefix("本地端口 ")
        && let Some(port) = rest.strip_suffix(" 已被占用")
    {
        return format!("Local port {port} is already in use");
    }
    if let Some(rest) = text.strip_prefix("远端端口 ")
        && let Some(port) = rest.strip_suffix(" 已被远端进程占用")
    {
        return format!("Remote port {port} is already in use on the server");
    }
    if let Some(rest) = text.strip_prefix("远端端口 ")
        && let Some(port) =
            rest.strip_suffix(" 被占用或服务器拒绝转发（请检查 AllowTcpForwarding）")
    {
        return format!(
            "Remote port {port} is in use or refused by server (check AllowTcpForwarding)"
        );
    }
    if let Some(rest) = text.strip_prefix("远端端口 ")
        && let Some(port) = rest.strip_suffix(" 被占用或服务器拒绝转发")
    {
        return format!("Remote port {port} is in use or refused by server");
    }
    if let Some(rest) = text.strip_prefix("远端端口 ")
        && let Some(port) = rest.strip_suffix(" 已被其他规则占用")
    {
        return format!("Remote port {port} is already used by another rule");
    }
    if let Some(rest) = text.strip_prefix("服务器未开启远端转发（AllowTcpForwarding=")
        && let Some(val) = rest.strip_suffix('）')
    {
        return format!("Remote forwarding is disabled on server (AllowTcpForwarding={val})");
    }
    if text == "反向 SOCKS5 仅支持服务器回环地址（127.0.0.1 / localhost / ::1）" {
        return "Reverse SOCKS5 only supports server loopback addresses (127.0.0.1 / localhost / ::1)".to_owned();
    }
    if text == "服务器禁止远端端口监听（PermitListen=none）" {
        return "Server forbids remote port listening (PermitListen=none)".to_owned();
    }
    if let Some(rest) = text.strip_prefix("非 root 用户无法监听 1024 以下远端端口（")
        && let Some(port) = rest.strip_suffix('）')
    {
        return format!("Non-root user cannot bind remote port below 1024 ({port})");
    }
    if text == "仅服务器本机可访问（服务器未开启 GatewayPorts）" {
        return "Only reachable on server localhost (GatewayPorts is disabled)".to_owned();
    }
    if let Some(rest) = text.strip_prefix("请求远端监听 ")
        && let Some(addr) = rest.strip_suffix(" 超时")
    {
        return format!("Timed out requesting remote listener {addr}");
    }
    if let Some(detail) = text.strip_prefix("远端端口转发失败：") {
        return format!("Remote port forward failed: {}", crate::i18n::error(detail));
    }
    if let Some(port) = text.strip_prefix("服务 :") {
        return format!("Service :{port}");
    }
    crate::i18n::error(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::TestAppContext;

    fn test_workspace(cx: &mut TestAppContext) -> Entity<TerminalWorkspace> {
        cx.update(gpui_kit::init);
        cx.add_empty_window().update(|window, cx| {
            cx.new(|cx| {
                TerminalWorkspace::new(
                    std::sync::Arc::new(kun_core::InProcessBackend::new()),
                    crate::theme::ThemeMode::Light,
                    14.,
                    Default::default(),
                    WeakEntity::new_invalid(),
                    window,
                    cx,
                )
            })
        })
    }

    fn detected_port(port: u16) -> DetectedPortEvent {
        DetectedPortEvent {
            connection_id: "test".into(),
            service: DetectedService {
                host: "127.0.0.1".into(),
                port,
                url: format!("http://127.0.0.1:{port}"),
                web: true,
                suggested_name: format!("Web {port}"),
            },
        }
    }

    #[gpui_kit::test]
    fn detected_pills_expire_independently_and_keep_panel_history(cx: &mut TestAppContext) {
        let ws = test_workspace(cx);
        ws.update(cx, |ws, cx| {
            ws.record_detected_port(&detected_port(3000), cx)
        });
        cx.executor().advance_clock(Duration::from_secs(10));
        ws.update(cx, |ws, cx| {
            ws.record_detected_port(&detected_port(3000), cx);
            ws.record_detected_port(&detected_port(5173), cx);
        });
        cx.executor().advance_clock(Duration::from_millis(19_999));
        ws.read_with(cx, |ws, _| {
            assert_eq!(ws.port_forwards.detected["test"].pills.len(), 2);
        });
        cx.executor().advance_clock(Duration::from_millis(1));
        ws.read_with(cx, |ws, _| {
            let entries = &ws.port_forwards.detected["test"];
            assert!(entries.pills.keys().copied().eq([1]));
            assert_eq!(entries.services[1].port, 5173);
        });
        cx.executor().advance_clock(Duration::from_secs(10));
        ws.read_with(cx, |ws, _| {
            let entries = &ws.port_forwards.detected["test"];
            assert!(entries.pills.is_empty());
            assert_eq!(entries.services.len(), 2);
        });
    }

    #[gpui_kit::test]
    fn closing_a_pill_does_not_resurface_older_services(cx: &mut TestAppContext) {
        let ws = test_workspace(cx);
        ws.update(cx, |ws, cx| {
            for port in 3000..3004 {
                ws.record_detected_port(&detected_port(port), cx);
            }
            assert_eq!(ws.port_forwards.detected["test"].pills.len(), 3);
            ws.dismiss_detected_pill("test", 2, cx);
            let entries = &ws.port_forwards.detected["test"];
            assert_eq!(entries.services.len(), 4);
            assert!(entries.pills.keys().copied().eq([1, 3]));
        });
    }

    #[gpui_kit::test]
    fn removing_a_connection_cancels_its_old_pill_timers(cx: &mut TestAppContext) {
        let ws = test_workspace(cx);
        let event = detected_port(8080);
        ws.update(cx, |ws, cx| ws.record_detected_port(&event, cx));
        cx.executor().advance_clock(Duration::from_secs(15));
        ws.update(cx, |ws, cx| {
            ws.remove_connection_port_forwards(&event.connection_id, cx);
            ws.record_detected_port(&event, cx);
        });
        cx.executor().advance_clock(Duration::from_secs(15));
        ws.read_with(cx, |ws, _| {
            assert_eq!(ws.port_forwards.detected["test"].pills.len(), 1);
        });
    }

    fn ssh_conn(id: &str, name: &str, host: &str, port: i32, group: &str) -> Connection {
        Connection {
            id: id.into(),
            name: name.into(),
            host: host.into(),
            port,
            username: "deploy".into(),
            group: group.into(),
            protocol: "ssh".into(),
            ..Default::default()
        }
    }

    #[gpui_kit::test]
    fn short_forward_dialog_keeps_port_suggestion_and_footer_visible(cx: &mut TestAppContext) {
        use gpui_kit::{Render, base::Root, test::TestWindowExt};

        struct Dialog(Entity<TerminalWorkspace>);
        impl Render for Dialog {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                div()
                    .size_full()
                    .relative()
                    .children(self.0.read(cx).render_port_forward_modal(
                        self.0.downgrade(),
                        &[],
                        &[],
                        &KunTheme::light(),
                        cx,
                    ))
            }
        }

        let ws = test_workspace(cx);
        let (_, cx) = cx.add_window_view(|window, cx| {
            cx.set_reduce_motion(true);
            ws.update(cx, |ws, cx| {
                ws.open_edit_port_forward_modal(
                    ssh_conn("test", "Server", "test.invalid", 22, "team"),
                    PortForwardRule {
                        id: "edit".into(),
                        ..Default::default()
                    },
                    window,
                    cx,
                );
                ws.port_forwards.modal.as_mut().unwrap().port_warning =
                    Some(ModalPortWarning::LocalPortInUse {
                        port: 3000,
                        suggested: 3001,
                    });
            });
            let view = cx.new(|_| Dialog(ws));
            Root::new(view, window, cx)
        });
        cx.simulate_resize(size(px(720.), px(400.)));
        cx.update(|window, app| {
            window.render_frame(app);
            let action = window.find("pf-modal-fix-port").bounds();
            let submit = window.find("pf-modal-submit").bounds();
            assert!(action.top() > window.find("pf-modal-close").bounds().bottom());
            assert!(action.bottom() < submit.top());
            assert!(submit.bottom() <= window.fully_visible_bounds().bottom());
        });
    }

    #[gpui_kit::test]
    fn reverse_socks5_mode_uses_loopback_defaults_and_validates_binding(cx: &mut TestAppContext) {
        use gpui_kit::{Render, base::Root, test::TestWindowExt};

        struct Dialog(Entity<TerminalWorkspace>);
        impl Render for Dialog {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                div()
                    .size_full()
                    .relative()
                    .children(self.0.read(cx).render_port_forward_modal(
                        self.0.downgrade(),
                        &[],
                        &[],
                        &KunTheme::light(),
                        cx,
                    ))
            }
        }

        let ws = test_workspace(cx);
        let (_, cx) = cx.add_window_view(|window, cx| {
            cx.set_reduce_motion(true);
            ws.update(cx, |ws, cx| {
                ws.open_new_port_forward_modal(
                    ssh_conn("test", "Server", "test.invalid", 22, "team"),
                    window,
                    cx,
                );
            });
            let view = cx.new(|_| Dialog(ws.clone()));
            Root::new(view, window, cx)
        });
        cx.simulate_resize(size(px(720.), px(900.)));
        cx.update(|window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("pf-open-browser").is_some());
            window.click("pf-dir-socks", cx);
            window.render_frame(cx);

            let state = ws.read(cx);
            let modal = state.port_forwards.modal.as_ref().unwrap();
            assert_eq!(modal.direction, PortForwardDirection::Remote);
            assert_eq!(modal.kind, PortForwardKind::Socks5);
            assert_eq!(modal.remote_host.read(cx).value().trim(), "127.0.0.1");
            assert_eq!(modal.remote_port.read(cx).value().trim(), "1080");
            assert!(window.try_find("pf-open-browser").is_none());
            let host_input = modal.remote_host.clone();

            host_input.update(cx, |input, cx| {
                input.set_value("0.0.0.0", window, cx);
            });
            ws.update(cx, |ws, cx| ws.refresh_modal_port_warning(cx));
            window.render_frame(cx);
            let state = ws.read(cx);
            let modal = state.port_forwards.modal.as_ref().unwrap();
            assert!(matches!(
                modal.port_warning,
                Some(ModalPortWarning::InvalidSocksHost)
            ));
        });
    }

    #[test]
    fn reverse_socks5_card_formats_loopback_and_ipv6_endpoints() {
        assert_eq!(
            format_forward_host_port("127.0.0.1", 1080),
            "127.0.0.1:1080"
        );
        assert_eq!(format_forward_host_port("::1", 1080), "[::1]:1080");
        assert_eq!(format_forward_host_port("[::1]", 1080), "[::1]:1080");
        assert_eq!(
            socks_proxy_command("127.0.0.1", 1080),
            "export ALL_PROXY=socks5h://127.0.0.1:1080"
        );
        assert_eq!(
            socks_proxy_command("::1", 1080),
            "export ALL_PROXY=socks5h://[::1]:1080"
        );
        assert!(is_loopback_forward_host("localhost"));
        assert!(is_loopback_forward_host("127.0.0.1"));
        assert!(!is_loopback_forward_host("0.0.0.0"));
    }

    fn with_forward_panel(
        cx: &mut TestAppContext,
        profiles: impl IntoIterator<Item = Connection>,
        test: impl FnOnce(Entity<TerminalWorkspace>, &mut gpui_kit::VisualTestContext),
    ) {
        use crate::app::{KunTerminalApp, ai_settings::AiProviders};
        use gpui_kit::base::Root;

        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("config.json"));
        for profile in profiles {
            store.save_connection(profile).unwrap();
        }
        cx.update(|cx| {
            cx.set_global(DesktopRuntime::with_config(store));
            cx.set_global(AiProviders::default());
            gpui_kit::init(cx);
        });
        let mut fixture = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            // Keep the app's profile store, but mount an empty workspace so
            // no real SSH or local terminal session starts.
            let app = cx.new(|cx| KunTerminalApp::new(None, None, window, cx));
            cx.set_reduce_motion(true);
            let ws = cx.new(|cx| {
                let mut ws = TerminalWorkspace::new(
                    std::sync::Arc::new(kun_core::InProcessBackend::new()),
                    crate::theme::ThemeMode::Light,
                    14.,
                    Default::default(),
                    app.downgrade(),
                    window,
                    cx,
                );
                ws.drawer = Some(super::super::Drawer::Forwards);
                ws
            });
            fixture = Some((app, ws.clone()));
            Root::new(ws, window, cx)
        });
        let (_app, ws) = fixture.unwrap();
        test(ws, cx);
    }

    #[gpui_kit::test]
    fn only_local_panes_can_pick_a_forward_target(cx: &mut TestAppContext) {
        use crate::terminal_workspace::{DetachedTerminal, SplitEdge};
        use gpui_kit::test::TestWindowExt;
        use kun_proto::SessionInfo;
        use std::sync::Arc;

        let a = ssh_conn("a", "Alpha", "alpha.invalid", 22, "team");
        let b = ssh_conn("b", "Beta", "beta.invalid", 22, "team");
        with_forward_panel(cx, [a.clone(), b.clone()], |ws, cx| {
            cx.simulate_resize(size(px(1100.), px(700.)));
            let local_tab = cx.update(|window, cx| {
                ws.update(cx, |ws, cx| {
                    let local = ws.mount_pane(
                        "local".into(),
                        SessionInfo::default(),
                        Arc::new(DetachedTerminal),
                        None,
                        cx,
                    );
                    ws.insert_tab("local".into(), local, "Local".into(), window, cx);
                    ws.active_tab_id.clone().unwrap()
                })
            });
            cx.update(|window, cx| {
                window.render_frame(cx);
                window.click("pf-conn-trigger", cx);
                window.render_frame(cx);
                window.click("pf-conn-opt-b", cx);
                let current = |cx: &App| {
                    ws.read(cx)
                        .active_target_connection(cx)
                        .unwrap()
                        .connection
                        .id
                };
                assert_eq!(current(cx), "b");

                let (pane_a, tab_a) = ws.update(cx, |ws, cx| {
                    let pane = ws.open_batch_ssh(&a, None, window, cx);
                    (pane, ws.active_tab_id.clone().unwrap())
                });
                window.render_frame(cx);
                assert!(window.try_find("pf-conn-trigger").is_none());
                assert!(window.try_find("pf-conn-static").is_some());
                assert_eq!(current(cx), "a");
                window.click("pf-new-rule", cx);
                ws.update(cx, |ws, _| {
                    assert_eq!(ws.port_forwards.modal.take().unwrap().connection.id, "a");
                });

                let pane_b = ws.update(cx, |ws, cx| {
                    let pane = ws.open_batch_ssh(&b, None, window, cx);
                    assert!(ws.merge_tab_into_active_split(
                        &tab_a,
                        None,
                        SplitEdge::Right,
                        window,
                        cx
                    ));
                    pane
                });
                assert_eq!(current(cx), "a");
                ws.update(cx, |ws, cx| ws.focus_pane_selection_only(&pane_b, cx));
                assert_eq!(current(cx), "b");
                ws.update(cx, |ws, cx| ws.focus_pane_selection_only(&pane_a, cx));
                assert_eq!(current(cx), "a");
                ws.update(cx, |ws, cx| ws.select_tab(Some(local_tab), cx));
                window.render_frame(cx);
                assert!(window.try_find("pf-conn-trigger").is_some());
                assert_eq!(current(cx), "b");
            });
        });
    }

    #[gpui_kit::test]
    fn missing_or_retargeted_ssh_profile_never_falls_back_to_another_server(
        cx: &mut TestAppContext,
    ) {
        use gpui_kit::test::TestWindowExt;
        use kun_proto::SessionInfo;

        let saved = ssh_conn("saved", "Server", "new.invalid", 22, "team");
        let missing = ssh_conn("removed", "Other", "other.invalid", 22, "team");
        with_forward_panel(cx, [saved.clone()], |ws, cx| {
            cx.update(|window, cx| {
                for profile in [&missing, &saved] {
                    ws.update(cx, |ws, cx| {
                        let id = ws.open_batch_ssh(profile, None, window, cx);
                        ws.recovery.attached(
                            &id,
                            &SessionInfo {
                                id: "original".into(),
                                connection_id: profile.id.clone(),
                                username: profile.username.clone(),
                                host: "old.invalid".into(),
                                ssh_port: 22,
                                ..Default::default()
                            },
                        );
                    });
                    window.render_frame(cx);
                    assert!(ws.read(cx).active_target_connection(cx).is_err());
                    assert!(window.try_find("pf-conn-trigger").is_none());
                    assert_eq!(window.find("pf-new-rule").disabled(), Some(true));
                }
            });
        });
    }

    #[gpui_kit::test]
    fn last_forward_delete_reveals_both_actions_and_cancel_restores_the_row(
        cx: &mut TestAppContext,
    ) {
        use gpui_kit::test::TestWindowExt;
        let profile = ssh_conn("test", "Server", "test.invalid", 22, "team");
        with_forward_panel(cx, [profile], |ws, cx| {
            ws.update(cx, |ws, cx| {
                for i in 0..8 {
                    ws.record_detected_port(&detected_port(3000 + i), cx);
                    ws.port_forwards.rules.push(PortForwardRule {
                        id: i.to_string(),
                        name: format!("Shared service {i}"),
                        scope: PortForwardScope::Shared,
                        group: "team".into(),
                        local_port: 4000 + i,
                        remote_port: 4000 + i,
                        ..Default::default()
                    });
                }
            });
            cx.update(|window, cx| {
                window.resize(size(px(790.), px(400.)));
                window.bounds_changed(cx);
                let handle = ws.read(cx).port_forwards.rules_scroll.handle.clone();
                handle.scroll_to_bottom();
                window.render_frame(cx);
                let before = handle.offset();
                assert!(before.y < px(0.));
                assert!(handle.bounds().size.height >= px(80.));
                window.click("pf-menu-7", cx);
                window.render_frame(cx);
                window.click("pf-menu-del-7", cx);
                window.render_frame(cx);
                window.render_frame(cx);
                assert!(handle.offset().y < before.y);
                for id in ["pf-confirm-del-7", "pf-cancel-del-7"] {
                    let button = window.find(id).bounds();
                    assert!(button.bottom() <= handle.bounds().bottom());
                    assert!(button.top() >= handle.bounds().top());
                }
                window.click("pf-cancel-del-7", cx);
                window.render_frame(cx);
                assert_eq!(handle.offset(), before);
                assert!(window.find_all("pf-confirm-del-7").is_empty());
            });
        });
    }

    #[test]
    fn connection_picker_sorts_live_then_rules_and_formats_addresses() {
        let connections = vec![
            ssh_conn("idle", "Idle Box", "10.0.0.4", 22, ""),
            ssh_conn("rules", "", "fe80::1", 0, "Infra"),
            ssh_conn("live", "Live API", "10.0.0.2", 2222, "Prod"),
        ];
        let live_ids = HashSet::from(["live".to_string()]);
        let rule_counts =
            HashMap::from([("rules".to_string(), (2, 0)), ("live".to_string(), (3, 1))]);

        let items = build_connection_picker_items(&connections, &live_ids, &rule_counts, "");

        let ids: Vec<&str> = items.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, vec!["live", "rules", "idle"]);
        assert!(items[0].is_live);
        assert_eq!(items[1].name, "fe80::1");
        assert_eq!(items[1].address, "deploy@[fe80::1]:22");
    }

    #[test]
    fn connection_picker_tie_breaks_within_tier_by_pinned_favorite_then_recent() {
        let with_meta = |id: &str, pinned: bool, favorite: bool, last_connected: &str| {
            let mut conn = ssh_conn(id, id, "10.0.0.1", 22, "Prod");
            conn.marks.pinned = pinned;
            conn.marks.favorite = favorite;
            conn.last_connected = last_connected.into();
            conn
        };
        let connections = vec![
            with_meta("never-a", false, false, "—"),
            with_meta("normal-recent", false, false, "2026-12-22 15:00"),
            with_meta("fav-old", false, true, "2026-12-10 09:00"),
            with_meta("fav-new", false, true, "2026-12-20 12:00"),
            with_meta("pinned-none", true, false, "-"),
            with_meta("never-b", false, false, ""),
        ];
        let items =
            build_connection_picker_items(&connections, &HashSet::new(), &HashMap::new(), "");
        let ids: Vec<&str> = items.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "pinned-none",
                "fav-new",
                "fav-old",
                "normal-recent",
                "never-a",
                "never-b"
            ]
        );
    }

    #[test]
    fn connection_picker_filters_by_name_host_username_and_group() {
        let connections = vec![
            ssh_conn("a", "Tencent Prod", "124.223.162.96", 22, "Cloud"),
            ssh_conn("b", "Ubuntu Lab", "192.168.11.131", 2222, "LocalLab"),
        ];
        let empty_live = HashSet::new();
        let empty_counts = HashMap::new();

        let by_group =
            build_connection_picker_items(&connections, &empty_live, &empty_counts, "cloud");
        assert_eq!(by_group.len(), 1);
        assert_eq!(by_group[0].id, "a");

        let by_host =
            build_connection_picker_items(&connections, &empty_live, &empty_counts, "192.168.11");
        assert_eq!(by_host.len(), 1);
        assert_eq!(by_host[0].id, "b");
        assert_eq!(by_host[0].address, "deploy@192.168.11.131:2222");

        let by_user =
            build_connection_picker_items(&connections, &empty_live, &empty_counts, "DEPLOY");
        assert_eq!(by_user.len(), 2);
    }

    #[test]
    fn shared_rules_follow_connection_group_and_private_rules_win_on_conflict() {
        let prod_a = ssh_conn("prod-a", "Prod A", "10.0.0.1", 22, "Prod");
        let prod_b = ssh_conn("prod-b", "Prod B", "10.0.0.2", 22, "Prod");
        let dev_a = ssh_conn("dev-a", "Dev A", "10.0.1.1", 22, "Dev");
        let default_conn = ssh_conn("def-1", "Default Box", "10.0.2.1", 22, "");

        let shared_web = PortForwardRule {
            id: "shared-web".into(),
            scope: PortForwardScope::Shared,
            group: "Prod".into(),
            name: "Web".into(),
            direction: PortForwardDirection::Local,
            local_host: "127.0.0.1".into(),
            local_port: 3000,
            remote_host: "127.0.0.1".into(),
            remote_port: 3000,
            ..Default::default()
        };
        let shared_redis = PortForwardRule {
            id: "shared-redis".into(),
            scope: PortForwardScope::Shared,
            group: "Prod".into(),
            name: "Redis".into(),
            direction: PortForwardDirection::Local,
            local_host: "127.0.0.1".into(),
            local_port: 6379,
            remote_host: "127.0.0.1".into(),
            remote_port: 6379,
            ..Default::default()
        };
        let shared_remote = PortForwardRule {
            id: "shared-remote".into(),
            scope: PortForwardScope::Shared,
            group: "Prod".into(),
            name: "Webhook".into(),
            direction: PortForwardDirection::Remote,
            local_host: "127.0.0.1".into(),
            local_port: 9000,
            remote_host: "0.0.0.0".into(),
            remote_port: 19000,
            ..Default::default()
        };
        let shared_default_group = PortForwardRule {
            id: "shared-default".into(),
            scope: PortForwardScope::Shared,
            group: String::new(),
            name: "Default App".into(),
            direction: PortForwardDirection::Local,
            local_host: "127.0.0.1".into(),
            local_port: 8080,
            remote_host: "127.0.0.1".into(),
            remote_port: 8080,
            ..Default::default()
        };
        // Private rules on prod_a overriding shared_web (via 0.0.0.0 overlap) and shared_remote.
        let private_web = PortForwardRule {
            id: "priv-web".into(),
            scope: PortForwardScope::Private,
            connection_id: "prod-a".into(),
            name: "Custom Web".into(),
            direction: PortForwardDirection::Local,
            local_host: "0.0.0.0".into(),
            local_port: 3000,
            remote_host: "127.0.0.1".into(),
            remote_port: 3001,
            ..Default::default()
        };
        let private_remote = PortForwardRule {
            id: "priv-remote".into(),
            scope: PortForwardScope::Private,
            connection_id: "prod-a".into(),
            name: "Custom Webhook".into(),
            direction: PortForwardDirection::Remote,
            local_host: "127.0.0.1".into(),
            local_port: 9001,
            remote_host: "127.0.0.1".into(),
            remote_port: 19000,
            ..Default::default()
        };

        let all = vec![
            shared_web,
            shared_redis,
            shared_remote,
            shared_default_group,
            private_web,
            private_remote,
        ];

        // On prod_a: shared_redis, priv_web, priv_remote are effective;
        // shared_web & shared_remote are overridden and ordered last.
        let resolved_a = resolve_rules_for_connection(&all, &prod_a);
        let ids_a: Vec<&str> = resolved_a.iter().map(|r| r.rule.id.as_str()).collect();
        assert_eq!(
            ids_a,
            vec![
                "shared-redis",
                "priv-web",
                "priv-remote",
                "shared-web",
                "shared-remote"
            ]
        );
        assert_eq!(resolved_a[0].overridden_by, None);
        assert_eq!(resolved_a[1].overridden_by, None);
        assert_eq!(resolved_a[2].overridden_by, None);
        assert_eq!(resolved_a[3].overridden_by.as_deref(), Some("Custom Web"));
        assert_eq!(
            resolved_a[4].overridden_by.as_deref(),
            Some("Custom Webhook")
        );

        // On prod_b: all 3 Prod shared rules are effective with no overrides.
        let resolved_b = resolve_rules_for_connection(&all, &prod_b);
        let ids_b: Vec<&str> = resolved_b.iter().map(|r| r.rule.id.as_str()).collect();
        assert_eq!(ids_b, vec!["shared-web", "shared-redis", "shared-remote"]);
        assert!(resolved_b.iter().all(|r| r.overridden_by.is_none()));

        // On dev_a: no rules match Dev group.
        assert!(resolve_rules_for_connection(&all, &dev_a).is_empty());

        // On default_conn: empty group matches shared_default_group.
        let resolved_def = resolve_rules_for_connection(&all, &default_conn);
        assert_eq!(resolved_def.len(), 1);
        assert_eq!(resolved_def[0].rule.id, "shared-default");
    }

    #[test]
    fn collects_ssh_groups_with_counts_and_preserves_missing_selected_group() {
        let ftp_conn = Connection {
            id: "ftp-1".into(),
            name: "FTP".into(),
            host: "10.0.0.4".into(),
            port: 21,
            username: "ftp".into(),
            group: "FtpOnly".into(),
            protocol: "ftp".into(),
            ..Default::default()
        };
        let empty_id_conn = ssh_conn("", "NoId", "10.0.0.5", 22, "Ghost");
        let connections = vec![
            ssh_conn("a", "A", "10.0.0.1", 22, "Prod"),
            ssh_conn("b", "B", "10.0.0.2", 22, " Prod "),
            ssh_conn("c", "C", "10.0.0.3", 22, ""),
            ftp_conn,
            empty_id_conn,
        ];
        let explicit_groups = vec!["Staging".to_string(), "Prod".to_string()];
        let groups = collect_ssh_groups(&connections, &explicit_groups, Some("Archived"));
        assert_eq!(
            groups,
            vec![
                ("".to_string(), 1),
                ("Archived".to_string(), 0),
                ("Prod".to_string(), 2),
                ("Staging".to_string(), 0),
            ]
        );
    }
}
