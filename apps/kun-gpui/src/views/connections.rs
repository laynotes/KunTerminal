pub(crate) mod columns;
pub(crate) mod drag;
pub(crate) mod group_color;
pub(crate) mod marks;
mod organize;

use crate::feedback::Timed;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::base::{FocusTrapElement, Popover, TestSupportExt};
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::input::{Input, InputContentType, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt, DropdownMenu, PopupMenuItem};
use gpui_kit::component::scroll::{ScrollableElement, Scrollbar};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Disableable, Icon, InteractiveElementExt, Selectable, Sizable};
use gpui_kit::{
    Anchor, AnyElement, App, ClickEvent, Context, Entity, Focusable, FontWeight, Hsla, MouseButton,
    Role, SharedString, Window, div, prelude::*, px,
};
use kun_core::forward::PortForwardRuleSummary;
use kun_core::{
    BastionDependents, HostKeyConflict, HostKeyConflictKind, bastion_dependents, is_ssh_capable,
    resolve_jump_chain, would_create_cycle_for_connection, would_create_cycle_for_group,
};
use kun_proto::{CommandState, Connection, JumpHostMode, PortForwardDirection, PortForwardRule};

use super::controls::{
    Button, action_button, compact_button, enter_backdrop, enter_feedback, enter_floating_popover,
    icon_button, micro_button, small_icon_button, toggle_button,
};
use crate::app::connections::{
    ConnectionAction, ConnectionConfirmation, ConnectionFilter, ConnectionUi, SshOperation,
    group_name, is_ftp,
};
use crate::app::{Feedback, KunTerminalApp};
use crate::i18n::tr;
use crate::theme::KunTheme;

// Match the terminal thumb without narrowing the native track or changing
// its hit testing, system visibility preference, or scroll gestures.
#[derive(IntoElement)]
struct ListScrollbar(Scrollbar, Hsla);

impl gpui_kit::RenderOnce for ListScrollbar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        if window.is_inspector_picking(cx) {
            return div();
        }
        let Self(bar, ink) = self;
        let clear = gpui_kit::transparent_black();
        div()
            .absolute()
            .inset_0()
            .child(bar.viewport_from_layout().styles(|styles| {
                styles
                    .track(|s| s.bg(clear).border_color(clear))
                    .thumb(|s| s.width(px(3.)).radius(px(3.)).bg(ink.opacity(0.32)))
                    .thumb_hover(|s| s.width(px(5.)).bg(ink.opacity(0.52)))
                    .thumb_active(|s| s.width(px(5.)).bg(ink.opacity(0.68)))
            }))
    }
}

fn actions_width() -> f32 {
    160.0
}

fn status_width() -> f32 {
    if crate::i18n::english() { 96.0 } else { 80.0 }
}

fn group_label(name: &str) -> &str {
    if name.is_empty() { tr("默认") } else { name }
}

fn format_group_connection_count(count: usize) -> String {
    if crate::i18n::english() {
        if count == 1 {
            "1 connection".to_owned()
        } else {
            format!("{count} connections")
        }
    } else {
        format!("{count} 个连接")
    }
}

fn format_group_forward_count(count: usize) -> String {
    if crate::i18n::english() {
        if count == 1 {
            "1 forward".to_owned()
        } else {
            format!("{count} forwards")
        }
    } else {
        format!("{count} 条转发")
    }
}

fn format_shared_forward_port_badge(rule: &PortForwardRule) -> Option<String> {
    let (primary_port, target_port) = match rule.direction {
        PortForwardDirection::Local => (rule.local_port, rule.remote_port),
        PortForwardDirection::Remote => (rule.remote_port, rule.local_port),
    };
    if primary_port != target_port {
        return Some(format!("{primary_port}→{target_port}"));
    }
    let single = format!(":{primary_port}");
    if rule.name.contains(&single) {
        None
    } else {
        Some(single)
    }
}

fn matches_connection_query(
    conn: &Connection,
    query: &str,
    all_connections: &[Connection],
    group_jump_hosts: &BTreeMap<String, String>,
) -> bool {
    if query.is_empty() {
        return true;
    }
    if [
        conn.name.as_str(),
        conn.host.as_str(),
        conn.username.as_str(),
    ]
    .iter()
    .any(|text| text.to_lowercase().contains(query))
    {
        return true;
    }
    resolve_jump_chain(conn, all_connections, group_jump_hosts)
        .map(|chain| {
            chain.hops.iter().any(|hop| {
                hop.name.to_lowercase().contains(query) || hop.host.to_lowercase().contains(query)
            })
        })
        .unwrap_or(false)
}

fn conn_short_label(conn: &Connection) -> String {
    let trimmed = conn.name.trim();
    if !trimmed.is_empty() {
        trimmed.to_owned()
    } else if !conn.host.trim().is_empty() {
        conn.host.trim().to_owned()
    } else {
        tr("当前主机").to_owned()
    }
}

fn format_chain_arrow_label(hops: &[Connection], target_label: &str) -> String {
    let mut parts = Vec::with_capacity(hops.len() + 2);
    parts.push(if crate::i18n::english() {
        "Local".to_owned()
    } else {
        "本地".to_owned()
    });
    for hop in hops {
        parts.push(conn_short_label(hop));
    }
    if !target_label.is_empty() {
        parts.push(target_label.to_owned());
    }
    parts.join(" → ")
}

fn format_bastion_dependents_summary(deps: &BastionDependents) -> String {
    let mut parts = Vec::new();
    if !deps.groups.is_empty() {
        if crate::i18n::english() {
            parts.push(format!("group(s): {}", deps.groups.join(", ")));
        } else {
            parts.push(format!("分组默认跳板（{}）", deps.groups.join("、")));
        }
    }
    if !deps.affected_connection_names.is_empty() {
        if crate::i18n::english() {
            parts.push(format!(
                "connection(s): {}",
                deps.affected_connection_names.join(", ")
            ));
        } else {
            parts.push(format!(
                "连接（{}）",
                deps.affected_connection_names.join("、")
            ));
        }
    }
    parts.join(if crate::i18n::english() { "; " } else { "；" })
}

fn format_search_in_all_label(match_count: usize) -> String {
    if crate::i18n::english() {
        if match_count == 1 {
            "Show 1 match in All connections".to_owned()
        } else {
            format!("Show {match_count} matches in All connections")
        }
    } else {
        format!("在全部连接中查看（{match_count}）")
    }
}

fn shared_forward_status_color(summary: PortForwardRuleSummary, theme: &KunTheme) -> Option<Hsla> {
    if summary.running > 0 {
        Some(theme.accent_text())
    } else if summary.starting > 0 {
        Some(theme.warning)
    } else if summary.error > 0 {
        Some(theme.danger)
    } else {
        None
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct GroupSidebarItem {
    key: String,
    connection_count: usize,
    connected_count: usize,
    shared_forward_count: usize,
    jump_host_name: Option<String>,
}

fn build_group_sidebar_items(
    connections: &[Connection],
    explicit_groups: &[String],
    group_jump_hosts: &BTreeMap<String, String>,
    port_forwards: &[PortForwardRule],
    connected_ids: &[String],
) -> Vec<GroupSidebarItem> {
    let mut named_groups = BTreeSet::new();
    let mut conn_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut connected_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut forward_counts: BTreeMap<String, usize> = BTreeMap::new();

    for group in group_jump_hosts.keys() {
        let trimmed = group.trim();
        if !trimmed.is_empty() {
            named_groups.insert(trimmed.to_owned());
        }
    }

    for conn in connections {
        let key = group_name(conn).to_owned();
        if !key.is_empty() {
            named_groups.insert(key.clone());
        }
        *conn_counts.entry(key.clone()).or_insert(0) += 1;
        if connected_ids.contains(&conn.id) {
            *connected_counts.entry(key).or_insert(0) += 1;
        }
    }

    for rule in port_forwards {
        if rule.is_shared() {
            let key = rule.group.trim().to_owned();
            if !key.is_empty() {
                named_groups.insert(key.clone());
            }
            *forward_counts.entry(key).or_insert(0) += 1;
        }
    }

    let default_conns = conn_counts.get("").copied().unwrap_or(0);
    let default_connected = connected_counts.get("").copied().unwrap_or(0);
    let default_forwards = forward_counts.get("").copied().unwrap_or(0);
    let mut items = Vec::new();
    if default_conns > 0 || default_forwards > 0 || named_groups.is_empty() {
        items.push(GroupSidebarItem {
            key: String::new(),
            connection_count: default_conns,
            connected_count: default_connected,
            shared_forward_count: default_forwards,
            jump_host_name: None,
        });
    }
    // Preserve the user's saved order. Older profiles can also name groups
    // that have no explicit entry, which stay sorted after the saved ones.
    let mut ordered = Vec::new();
    let mut seen = BTreeSet::new();
    for group in explicit_groups {
        let key = group.trim();
        if !key.is_empty() && seen.insert(key) {
            named_groups.remove(key);
            ordered.push(key.to_owned());
        }
    }
    for key in ordered.into_iter().chain(named_groups) {
        let jump_host_name = group_jump_hosts
            .get(&key)
            .and_then(|jump_id| connections.iter().find(|c| c.id.trim() == jump_id.trim()))
            .map(conn_short_label);
        items.push(GroupSidebarItem {
            connection_count: conn_counts.get(&key).copied().unwrap_or(0),
            connected_count: connected_counts.get(&key).copied().unwrap_or(0),
            shared_forward_count: forward_counts.get(&key).copied().unwrap_or(0),
            jump_host_name,
            key,
        });
    }
    items
}

pub(crate) struct ConnectionTransfer {
    pub import_path: Entity<InputState>,
    pub export_path: Entity<InputState>,
    pub message: Option<Feedback>,
}

#[allow(dead_code)]
impl ConnectionTransfer {
    pub fn new(window: &mut Window, cx: &mut Context<KunTerminalApp>) -> Self {
        let import_path = cx.new(|cx| InputState::new(window, cx));
        crate::i18n::placeholder(
            &import_path,
            "文件或目录路径，例如 ~/.ssh/config",
            window,
            cx,
        );
        let export_path = cx
            .new(|cx| InputState::new(window, cx).default_value("~/KunTerminal-connections.json"));
        crate::i18n::placeholder(&export_path, "导出文件路径", window, cx);
        cx.subscribe_in(
            &import_path,
            window,
            |app, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    app.handle_connection_action(ConnectionAction::ImportConnections, window, cx);
                }
            },
        )
        .detach();
        cx.subscribe_in(
            &export_path,
            window,
            |app, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    app.handle_connection_action(ConnectionAction::ExportConnections, window, cx);
                }
            },
        )
        .detach();
        Self {
            import_path,
            export_path,
            message: None,
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        let focus = self.import_path.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
    }
}

pub(crate) struct GroupEditor {
    pub color: Option<crate::persistence::TabColor>,
    pub renaming: Option<String>,
    pub name: Entity<InputState>,
    pub error: Option<crate::feedback::FormError>,
}

impl GroupEditor {
    pub fn new(
        renaming: Option<String>,
        window: &mut Window,
        cx: &mut Context<KunTerminalApp>,
    ) -> Self {
        let initial = renaming.clone().unwrap_or_default();
        let name = cx.new(|cx| InputState::new(window, cx).default_value(initial));
        crate::i18n::placeholder(&name, "例如 生产环境", window, cx);
        cx.subscribe_in(
            &name,
            window,
            |app, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    app.clear_group_editor_error();
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    app.handle_connection_action(ConnectionAction::SaveGroupDialog, window, cx);
                }
                _ => {}
            },
        )
        .detach();
        Self {
            renaming,
            name,
            color: None,
            error: None,
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        let focus = self.name.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
    }
}

struct LoginCommandChoice {
    id: String,
    label: String,
    sends_secret: bool,
}

pub(crate) struct LoginCommandPicker {
    choices: Rc<[LoginCommandChoice]>,
    selected: String,
    warning: Option<&'static str>,
}

impl LoginCommandPicker {
    #[cfg(test)]
    fn new(commands: &CommandState, id: String) -> Self {
        Self::for_connection(commands, id, None, None)
    }

    fn for_connection(
        commands: &CommandState,
        id: String,
        conn_id: Option<&str>,
        server_group: Option<&str>,
    ) -> Self {
        // Keep only display metadata. Never use a command body as the fallback title.
        let mut eligible: Vec<&kun_proto::CustomCommand> = commands
            .commands
            .iter()
            .filter(|command| command.id == id || command.matches_context(conn_id, server_group))
            .collect();
        eligible.sort_by_key(|command| command.scope.priority());
        let choices = eligible
            .into_iter()
            .filter_map(|command| {
                let title = if command.title.trim().is_empty() {
                    command.name.trim()
                } else {
                    command.title.trim()
                };
                if command.id.trim().is_empty()
                    || title.is_empty()
                    || (command.command.trim().is_empty()
                        && command.steps.is_empty()
                        && command.switch_user.is_none())
                {
                    return None;
                }
                let mut label = match command.scope {
                    kun_proto::ResourceScope::Private => {
                        format!("{} / {title}", tr("私有"))
                    }
                    kun_proto::ResourceScope::Group if !command.server_group.trim().is_empty() => {
                        format!("{} / {title}", command.server_group.trim())
                    }
                    _ => title.to_owned(),
                };
                if !command.steps.is_empty() || command.switch_user.is_some() {
                    label.push_str(" · ");
                    label.push_str(tr(if crate::terminal_view::su_target(command).is_some() {
                        "切换用户"
                    } else {
                        "多步交互"
                    }));
                }
                let sends_secret = command.steps.iter().any(|step| step.secret)
                    || command
                        .switch_user
                        .as_ref()
                        .is_some_and(|spec| spec.has_password || !spec.password.is_empty());
                Some(LoginCommandChoice {
                    id: command.id.clone(),
                    label,
                    sends_secret,
                })
            })
            .collect();
        let mut picker = Self {
            choices,
            selected: String::new(),
            warning: None,
        };
        picker.select(id);
        picker
    }

    pub(crate) fn select(&mut self, id: String) {
        self.warning = None;
        self.selected = id;
        if !self.selected.is_empty() && self.choice().is_none() {
            self.selected.clear();
            self.warning = Some("原命令已删除或不可用，保存后将解除绑定。");
        }
    }

    pub(crate) fn target_changed(&mut self) {
        if !self.selected.is_empty() {
            self.selected.clear();
            self.warning = Some("目标主机或账号已更改，请重新选择登录命令。");
        }
    }

    fn choice(&self) -> Option<&LoginCommandChoice> {
        self.choices
            .iter()
            .find(|choice| choice.id == self.selected)
    }
}

pub(crate) struct ConnectionEditor {
    original: Connection,
    name: Entity<InputState>,
    host: Entity<InputState>,
    port: Entity<InputState>,
    username: Entity<InputState>,
    group: Entity<InputState>,
    password: Entity<InputState>,
    key_path: Entity<InputState>,
    passphrase: Entity<InputState>,
    pub use_key: bool,
    pub login_command: LoginCommandPicker,
    pub jump_mode: JumpHostMode,
    pub jump_host_id: String,
    pub feedback: Option<Timed<Feedback>>,
}

impl ConnectionEditor {
    pub(crate) fn set_reconnect(&mut self, value: Option<bool>) {
        self.original.auto_reconnect = value;
    }

    pub fn new(
        original: Connection,
        commands: CommandState,
        window: &mut Window,
        cx: &mut Context<KunTerminalApp>,
    ) -> Self {
        let is_new = original.id.is_empty();
        let port = if original.port > 0 {
            original.port
        } else if is_ftp(&original) {
            21
        } else {
            22
        };
        let use_key = original.auth_type.trim().eq_ignore_ascii_case("key");
        let login_command = LoginCommandPicker::for_connection(
            &commands,
            original.login_command_id.clone(),
            (!original.id.trim().is_empty()).then_some(original.id.as_str()),
            (!original.group.trim().is_empty()).then_some(original.group.as_str()),
        );
        let jump_mode = original.jump_mode;
        let jump_host_id = original.jump_host_id.clone();
        let mut input = |value: &str, placeholder: &'static str, masked| {
            let field = cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value(value.to_owned())
                    .masked(masked)
            });
            crate::i18n::placeholder(&field, placeholder, window, cx);
            field
        };
        let name = input(&original.name, "例如 生产服务器", false);
        let host = input(&original.host, "域名或 IP 地址", false);
        let port_input = input(&port.to_string(), "22", false);
        let username = input(&original.username, "SSH 用户名", false);
        let group = input(&original.group, "默认", false);
        let password = input(
            "",
            if is_new {
                "输入密码"
            } else {
                "留空以保留已保存的密码"
            },
            true,
        );
        let key_path = input(private_key(&original), "~/.ssh/id_ed25519", false);
        let passphrase = input(
            "",
            if is_new {
                "没有口令时可留空"
            } else {
                "留空以保留已保存的口令"
            },
            true,
        );
        for watched in [&name, &host, &port_input, &username, &group] {
            let target_field = watched == &host || watched == &port_input || watched == &username;
            cx.subscribe(watched, move |app, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    if target_field {
                        app.connection_target_changed();
                    }
                    cx.notify();
                }
            })
            .detach();
        }
        Self {
            name,
            host,
            port: port_input,
            username,
            group,
            password,
            key_path,
            passphrase,
            original,
            use_key,
            login_command,
            jump_mode,
            jump_host_id,
            feedback: None,
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        let focus = self.name.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
    }

    pub fn connection(&self, cx: &App) -> Result<Connection, String> {
        let value = |state: &Entity<InputState>| state.read(cx).value().to_string();
        let trimmed = |state: &Entity<InputState>| value(state).trim().to_string();
        let mut conn = self.original.clone();
        conn.name = trimmed(&self.name);
        conn.host = trimmed(&self.host);
        conn.username = trimmed(&self.username);
        if conn.name.is_empty() || conn.host.is_empty() || conn.username.is_empty() {
            return Err("请填写连接别名、主机和用户名。".to_string());
        }
        conn.port = trimmed(&self.port)
            .parse::<u16>()
            .ok()
            .filter(|port| *port > 0)
            .map(i32::from)
            .ok_or_else(|| "端口须为 1 到 65535 之间的整数。".to_string())?;
        conn.group = trimmed(&self.group);
        conn.protocol = if is_ftp(&self.original) || conn.port == 21 {
            "ftp"
        } else {
            "ssh"
        }
        .to_string();
        conn.auth_type = if self.use_key { "key" } else { "password" }.to_string();
        if self.use_key {
            let path = trimmed(&self.key_path);
            if path.is_empty() && !is_ftp(&conn) {
                return Err("请填写 SSH 私钥文件路径。".to_string());
            }
            if path != private_key(&self.original) {
                conn.private_key_path = path;
                conn.private_key_name.clear();
            }
            conn.passphrase = value(&self.passphrase);
        } else {
            conn.password = value(&self.password);
        }
        if is_ftp(&conn) {
            conn.login_command_id.clear();
            conn.auto_reconnect = None;
            conn.jump_mode = JumpHostMode::Direct;
            conn.jump_host_id.clear();
        } else {
            conn.login_command_id = self.login_command.selected.clone();
            conn.jump_mode = self.jump_mode;
            if self.jump_mode == JumpHostMode::Custom {
                let jump_id = self.jump_host_id.trim();
                if jump_id.is_empty() {
                    return Err("指定跳板机模式下请选择跳板主机。".to_string());
                }
                conn.jump_host_id = jump_id.to_owned();
            } else {
                conn.jump_host_id.clear();
            }
        }
        if !conn.password.is_empty()
            || (conn.auth_type == "key" && !conn.private_key_path.trim().is_empty())
        {
            conn.needs_credentials = false;
        }
        Ok(conn)
    }
}

fn private_key(conn: &Connection) -> &str {
    let path = conn.private_key_path.trim();
    if path.is_empty() {
        conn.private_key_name.trim()
    } else {
        path
    }
}

pub(crate) fn visible_connections<'a>(
    connections: &'a [Connection],
    group_jump_hosts: &BTreeMap<String, String>,
    connected_ids: &[String],
    state: &ConnectionUi,
    query: &str,
) -> Vec<&'a Connection> {
    let mut filtered: Vec<_> = connections
        .iter()
        .filter(|conn| {
            let matches_filter = match &state.filter {
                ConnectionFilter::All => true,
                ConnectionFilter::Favorites => conn.marks.favorite,
                ConnectionFilter::Connected => connected_ids.contains(&conn.id),
                ConnectionFilter::RecentImported => !conn.imported_from.trim().is_empty(),
                ConnectionFilter::NeedsCredentials => conn.needs_credentials,
                ConnectionFilter::Group(group) => group == group_name(conn),
            };
            matches_filter && matches_connection_query(conn, query, connections, group_jump_hosts)
        })
        .collect();
    state.columns.sort(
        &state.filter,
        &mut filtered,
        connected_ids,
        connections,
        group_jump_hosts,
    );
    filtered
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn render_connections_view(
    settings: &kun_proto::Settings,
    connections: &[Connection],
    explicit_groups: &[String],
    group_jump_hosts: &BTreeMap<String, String>,
    port_forwards: &[PortForwardRule],
    connected_ids: &[String],
    connecting_ids: &[String],
    state: &ConnectionUi,
    theme: &KunTheme,
    cx: &mut Context<KunTerminalApp>,
) -> AnyElement {
    let busy = state.progress.is_some();
    let query = state.search.read(cx).value().trim().to_lowercase();
    let sidebar_groups = build_group_sidebar_items(
        connections,
        explicit_groups,
        group_jump_hosts,
        port_forwards,
        connected_ids,
    );
    let available_groups: Vec<String> = sidebar_groups
        .iter()
        .filter(|g| !g.key.is_empty())
        .map(|g| g.key.clone())
        .collect();
    let total_count = connections.len();
    let active_count = connections
        .iter()
        .filter(|conn| connected_ids.contains(&conn.id))
        .count();
    let favorite_count = connections
        .iter()
        .filter(|conn| conn.marks.favorite)
        .count();
    let recent_import_count = connections
        .iter()
        .filter(|conn| !conn.imported_from.trim().is_empty())
        .count();
    let needs_credentials_count = connections
        .iter()
        .filter(|conn| conn.needs_credentials)
        .count();
    let filtered = visible_connections(connections, group_jump_hosts, connected_ids, state, &query);
    let selected: Vec<_> = filtered
        .iter()
        .copied()
        .filter(|conn| state.selected.contains(&conn.id))
        .collect();

    let drag = drag::Sources::new(&selected, &sidebar_groups, state, &query, cx);
    let show_group_badge = !matches!(state.filter, ConnectionFilter::Group(_));

    let sidebar = div()
        .w(px(228.0))
        .h_full()
        .flex_shrink_0()
        .bg(theme.canvas)
        .border_r_1()
        .border_color(theme.line)
        .flex()
        .flex_col()
        .child(
            div()
                .p(px(8.0))
                .flex_shrink_0()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    sidebar_nav_item(
                        "connection-nav-all",
                        Icon::new(IconName::Server).size(px(14.0)),
                        tr("全部连接"),
                        total_count,
                        matches!(state.filter, ConnectionFilter::All),
                        theme,
                    )
                    .test_support()
                    .on_click(cx.listener(|app, _, window, cx| {
                        app.handle_connection_action(
                            ConnectionAction::Filter(ConnectionFilter::All),
                            window,
                            cx,
                        );
                    })),
                )
                .child(
                    sidebar_nav_item(
                        "connection-nav-favorites",
                        Icon::new(IconName::Star).size(px(14.0)),
                        marks::favorites_label(),
                        favorite_count,
                        matches!(state.filter, ConnectionFilter::Favorites),
                        theme,
                    )
                    .map(|el| drag::favorites(el, busy, theme, cx))
                    .test_support()
                    .on_click(cx.listener(|app, _, window, cx| {
                        app.handle_connection_action(
                            ConnectionAction::Filter(ConnectionFilter::Favorites),
                            window,
                            cx,
                        );
                    })),
                )
                .child(
                    sidebar_nav_item(
                        "connection-nav-connected",
                        Icon::new(IconName::Activity).size(px(14.0)),
                        tr("已连接"),
                        active_count,
                        matches!(state.filter, ConnectionFilter::Connected),
                        theme,
                    )
                    .test_support()
                    .on_click(cx.listener(|app, _, window, cx| {
                        app.handle_connection_action(
                            ConnectionAction::Filter(ConnectionFilter::Connected),
                            window,
                            cx,
                        );
                    })),
                )
                .child(
                    sidebar_nav_item(
                        "connection-nav-recent",
                        Icon::new(IconName::Download).size(px(14.0)),
                        tr("最近导入"),
                        recent_import_count,
                        matches!(state.filter, ConnectionFilter::RecentImported),
                        theme,
                    )
                    .test_support()
                    .on_click(cx.listener(|app, _, window, cx| {
                        app.handle_connection_action(
                            ConnectionAction::Filter(ConnectionFilter::RecentImported),
                            window,
                            cx,
                        );
                    })),
                )
                .child(
                    sidebar_nav_item(
                        "connection-nav-needs-credentials",
                        Icon::new(IconName::KeyRound).size(px(14.0)),
                        tr("待补充凭据"),
                        needs_credentials_count,
                        matches!(state.filter, ConnectionFilter::NeedsCredentials),
                        theme,
                    )
                    .test_support()
                    .on_click(cx.listener(|app, _, window, cx| {
                        app.handle_connection_action(
                            ConnectionAction::Filter(ConnectionFilter::NeedsCredentials),
                            window,
                            cx,
                        );
                    })),
                ),
        )
        .child(div().mx(px(10.0)).h(px(1.0)).bg(theme.line_soft))
        .child(
            div()
                .pl(px(18.0))
                .pr(px(13.0))
                .pt(px(10.0))
                .pb(px(4.0))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(11.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.secondary_text())
                        .child(tr("连接分组")),
                )
                .child(
                    small_icon_button("connection-group-add", IconName::Plus, tr("新建分组"))
                        .disabled(busy)
                        .on_click(cx.listener(|app, _, window, cx| {
                            app.handle_connection_action(
                                ConnectionAction::OpenNewGroup,
                                window,
                                cx,
                            );
                        })),
                ),
        )
        .child(
            div()
                .id("connection-groups-list")
                .px(px(8.0))
                .pb(px(12.0))
                .flex()
                .flex_col()
                .gap(px(4.0))
                .children(sidebar_groups.into_iter().enumerate().map(|(index, item)| {
                    let selected = matches!(
                        &state.filter,
                        ConnectionFilter::Group(active) if active == &item.key
                    );
                    render_group_sidebar_item(index, item, &drag, selected, busy, theme, cx)
                }))
                .map(|el| drag::viewport("groups-viewport", el, &state.drag.groups, theme)),
        );

    let header_title = match &state.filter {
        ConnectionFilter::All => tr("全部连接").to_owned(),
        ConnectionFilter::Favorites => marks::favorites_label().to_owned(),
        ConnectionFilter::Connected => tr("已连接").to_owned(),
        ConnectionFilter::RecentImported => tr("最近导入").to_owned(),
        ConnectionFilter::NeedsCredentials => tr("待补充凭据").to_owned(),
        ConnectionFilter::Group(group) => group_label(group).to_owned(),
    };

    let selected_group_jump_name = match &state.filter {
        ConnectionFilter::Group(group) if !group.is_empty() => group_jump_hosts
            .get(group)
            .and_then(|id| connections.iter().find(|c| c.id.trim() == id.trim()))
            .map(conn_short_label),
        _ => None,
    };

    let shared_strip = match &state.filter {
        ConnectionFilter::Group(group) => {
            let group_key = group.clone();
            let shared_rules: Vec<&PortForwardRule> = port_forwards
                .iter()
                .filter(|rule| rule.is_shared() && rule.group.trim() == group_key)
                .collect();
            Some(render_group_shared_forwards_strip(
                &group_key,
                &shared_rules,
                selected_group_jump_name.as_deref(),
                busy,
                theme,
                cx,
            ))
        }
        _ => None,
    };

    let group_jump_picker = match &state.filter {
        ConnectionFilter::Group(group) if !group.is_empty() => Some(render_group_jump_host_picker(
            group,
            connections,
            group_jump_hosts,
            busy,
            theme,
            cx,
        )),
        _ => None,
    };

    let main_pane = div()
        .flex_1()
        .min_w_0()
        .h_full()
        .flex()
        .flex_col()
        .bg(theme.surface)
        .child(
            div()
                .px(px(20.0))
                .py(px(12.0))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_between()
                .flex_wrap()
                .gap(px(12.0))
                .border_b_1()
                .border_color(theme.line)
                .child(
                    div()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .flex_wrap()
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text)
                                .child(header_title),
                        )
                        .children(group_jump_picker),
                )
                .child(
                    div()
                        .max_w_full()
                        .min_w_0()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .id("connection-search-area")
                                .w(px(230.0))
                                .max_w_full()
                                .child(
                                    Input::new(&state.search)
                                        .small()
                                        .h(px(28.0))
                                        .cleanable(true)
                                        .aria_label(crate::i18n::tr("搜索连接"))
                                        .prefix(Icon::new(IconName::Search).size(px(14.0))),
                                )
                                .test_support(),
                        )
                        .child(state.columns.order_menu(&state.filter, theme, cx))
                        .child(state.columns.menu(&state.filter, cx))
                        .child(
                            dispatch_button(
                                compact_button("connection-transfer", tr("导入 / 导出")),
                                ConnectionAction::OpenTransfer,
                                cx,
                            )
                            .disabled(busy),
                        )
                        .child(
                            dispatch_button(
                                compact_button("connection-add", tr("新建连接"))
                                    .primary()
                                    .icon(IconName::Plus)
                                    .px(px(12.0)),
                                ConnectionAction::New,
                                cx,
                            )
                            .disabled(busy),
                        ),
                ),
        )
        .children(shared_strip)
        .child(organize::toolbar(
            &selected,
            &available_groups,
            busy,
            theme,
            cx,
        ))
        .when_some(state.undo_move.as_deref(), |el, moves| {
            el.child(organize::undo_bar(moves, busy, theme, cx))
        })
        .children(render_feedback(
            "connection-feedback-enter",
            state.progress,
            state.feedback.as_deref(),
            theme,
            cx,
        ))
        .child(
            div()
                .id("connections-table")
                .track_focus(&state.table_focus)
                .on_key_down(cx.listener(KunTerminalApp::connection_list_key))
                .on_click(cx.listener(|app, _, window, cx| {
                    app.clear_connection_selection(window, cx);
                }))
                .size_full()
                .overflow_x_scroll()
                .track_scroll(&state.table_scroll)
                .lock_scroll_axis()
                .child(
                    div()
                        .size_full()
                        .min_w(px(state.columns.min_width()))
                        .flex()
                        .flex_col()
                        .child(state.columns.header(
                            &state.filter,
                            selected.len(),
                            filtered.len(),
                            theme,
                            cx,
                        ))
                        .child(if filtered.is_empty() {
                            let empty_all = connections.is_empty();
                            let empty_connected =
                                matches!(state.filter, ConnectionFilter::Connected)
                                    && query.is_empty();
                            let empty_group = matches!(state.filter, ConnectionFilter::Group(_))
                                && query.is_empty();
                            let empty_recent =
                                matches!(state.filter, ConnectionFilter::RecentImported)
                                    && query.is_empty();
                            let empty_needs = matches!(
                                state.filter,
                                ConnectionFilter::NeedsCredentials
                            ) && query.is_empty();
                            let empty_text = if empty_all {
                                tr("暂无保存的连接")
                            } else if matches!(state.filter, ConnectionFilter::Favorites)
                                && query.is_empty()
                            {
                                marks::no_favorites()
                            } else if empty_connected {
                                tr("当前没有活动连接")
                            } else if empty_recent {
                                tr("暂无最近导入的连接")
                            } else if empty_needs {
                                tr("当前没有待补充凭据的连接")
                            } else if empty_group {
                                tr("该分组暂无连接")
                            } else {
                                tr("没有符合筛选条件的连接")
                            };
                            let all_query_matches = if !query.is_empty()
                                && !matches!(state.filter, ConnectionFilter::All)
                            {
                                connections
                                    .iter()
                                    .filter(|conn| {
                                        matches_connection_query(
                                            conn,
                                            &query,
                                            connections,
                                            group_jump_hosts,
                                        )
                                    })
                                    .count()
                            } else {
                                0
                            };
                            div()
                                .flex_1()
                                .flex()
                                .flex_col()
                                .items_center()
                                .justify_center()
                                .gap(px(12.0))
                                .text_sm()
                                .text_color(theme.secondary_text())
                                .child(Icon::new(IconName::Server).size(px(34.0)))
                                .child(empty_text)
                                .when(all_query_matches > 0, |el| {
                                    el.child(dispatch_button(
                                        action_button(
                                            "connection-search-all",
                                            format_search_in_all_label(all_query_matches),
                                        )
                                        .icon(IconName::Search),
                                        ConnectionAction::Filter(ConnectionFilter::All),
                                        cx,
                                    ))
                                })
                                .when(empty_all, |el| {
                                    el.child(
                                        div()
                                            .flex()
                                            .flex_wrap()
                                            .items_center()
                                            .justify_center()
                                            .gap(px(8.0))
                                            .child(dispatch_button(
                                                action_button(
                                                    "connection-open-local",
                                                    tr("打开本地终端"),
                                                ),
                                                ConnectionAction::OpenLocal,
                                                cx,
                                            ))
                                            .child(dispatch_button(
                                                action_button(
                                                    "connection-open-guide",
                                                    tr("交互式功能导览"),
                                                )
                                                .icon(IconName::Info),
                                                ConnectionAction::OpenGuide,
                                                cx,
                                            )),
                                    )
                                })
                                .when(!empty_all && empty_group, |el| {
                                    el.child(
                                        dispatch_button(
                                            action_button("connection-empty-add", tr("新建连接"))
                                                .primary()
                                                .icon(IconName::Plus),
                                            ConnectionAction::New,
                                            cx,
                                        )
                                        .disabled(busy),
                                    )
                                })
                                .into_any_element()
                        } else {
                            div()
                                .id("connections-list")
                                .children(filtered.into_iter().enumerate().map(|(index, conn)| {
                                    render_connection_row(
                                        conn,
                                        settings,
                                        index,
                                        &drag,
                                        connections,
                                        group_jump_hosts,
                                        show_group_badge,
                                        &available_groups,
                                        connected_ids.contains(&conn.id),
                                        connecting_ids.contains(&conn.id),
                                        busy,
                                        state,
                                        theme,
                                        cx,
                                    )
                                }))
                                .map(|el| {
                                    drag::viewport(
                                        "connections-viewport",
                                        el,
                                        &state.drag.rows,
                                        theme,
                                    )
                                })
                                .into_any_element()
                        }),
                )
                // Keep the viewport constrained even if an alias is wider than the window.
                .map(|table| {
                    div()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .overflow_hidden()
                        .child(table)
                        .child(ListScrollbar(
                            Scrollbar::horizontal(&state.table_scroll),
                            theme.secondary_text(),
                        ))
                }),
        );

    div()
        .size_full()
        .flex()
        .flex_row()
        .overflow_hidden()
        .bg(theme.surface)
        .child(sidebar)
        .child(main_pane)
        .into_any_element()
}

fn sidebar_nav_item(
    id: impl Into<gpui_kit::ElementId>,
    icon: impl IntoElement,
    label: impl Into<SharedString>,
    count: usize,
    selected: bool,
    theme: &KunTheme,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    let label = label.into();
    div()
        .id(id)
        .h(px(32.0))
        .pl(px(10.0))
        .pr(px(7.0))
        .rounded(px(7.0))
        .cursor_pointer()
        .flex()
        .items_center()
        .gap(px(8.0))
        .when(selected, |el| el.bg(theme.primary_soft))
        .when(!selected, |el| el.hover(|s| s.bg(theme.surface_hover)))
        .child(
            div()
                .flex_shrink_0()
                .text_color(if selected {
                    theme.accent_text()
                } else {
                    theme.secondary_text()
                })
                .child(icon),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_xs()
                .font_weight(if selected {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .text_color(if selected {
                    theme.accent_text()
                } else {
                    theme.text
                })
                .child(label),
        )
        .child(
            div()
                .flex_shrink_0()
                .min_w(px(20.0))
                .px(px(6.0))
                .py(px(1.0))
                .rounded_full()
                .bg(if selected {
                    theme.surface
                } else {
                    theme.surface_strong
                })
                .text_center()
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if selected {
                    theme.accent_text()
                } else {
                    theme.secondary_text()
                })
                .child(count.to_string()),
        )
}

fn render_group_sidebar_item(
    index: usize,
    item: GroupSidebarItem,
    drag: &drag::Sources,
    selected: bool,
    busy: bool,
    theme: &KunTheme,
    cx: &mut Context<KunTerminalApp>,
) -> AnyElement {
    let app_weak = cx.weak_entity();
    let is_named = !item.key.is_empty();
    let group_key = item.key.clone();
    let label = group_label(&item.key).to_owned();
    let icon = Icon::new(if item.key.is_empty() {
        IconName::Folder
    } else {
        IconName::Layers
    })
    .size(px(14.0))
    .flex_shrink_0()
    .text_color(
        group_color::current(&item.key, cx)
            .color()
            .unwrap_or_else(|| {
                if selected {
                    theme.accent_text()
                } else {
                    theme.secondary_text()
                }
            }),
    );

    let jump_indicator = item.jump_host_name.clone().map(|jump_name| {
        let tip = if crate::i18n::english() {
            format!("Default jump host: {jump_name}")
        } else {
            format!("默认跳板机：{jump_name}")
        };
        div()
            .id(SharedString::from(format!("connection-group-jh-{index}")))
            .size(px(18.0))
            .rounded(px(4.0))
            .flex_shrink_0()
            .bg(if selected {
                theme.surface
            } else {
                theme.primary_soft
            })
            .flex()
            .items_center()
            .justify_center()
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            .child(
                Icon::new(IconName::CornerDownRight)
                    .size(px(11.0))
                    .text_color(theme.accent_text()),
            )
    });

    let body = div()
        .id(SharedString::from(format!("connection-group-{index}")))
        .map(|el| drag.group(el, index, &item.key, busy, theme, cx))
        .test_support()
        .w_full()
        .px(px(9.0))
        .py(px(7.0))
        .cursor_pointer()
        .flex()
        .flex_col()
        .gap(px(3.0))
        .on_click(cx.listener(move |app, _, window, cx| {
            app.handle_connection_action(
                ConnectionAction::Filter(ConnectionFilter::Group(group_key.clone())),
                window,
                cx,
            );
        }))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .h(px(18.0))
                .when(is_named, |el| el.pr(px(24.0)))
                .child(icon)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .font_weight(if selected {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .text_color(if selected {
                            theme.accent_text()
                        } else {
                            theme.text
                        })
                        .child(label),
                )
                .children(jump_indicator),
        )
        .child(
            div()
                .pl(px(21.0))
                .flex()
                .items_center()
                .gap(px(6.0))
                .text_size(px(11.0))
                .line_height(px(14.0))
                .child(
                    div()
                        .flex_shrink_0()
                        .text_color(theme.secondary_text())
                        .child(format_group_connection_count(item.connection_count)),
                )
                .when(item.shared_forward_count > 0, |el| {
                    el.child(div().flex_shrink_0().text_color(theme.muted).child("·"))
                        .child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .gap(px(3.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.accent_text())
                                .child(
                                    Icon::new(IconName::ArrowLeftRight)
                                        .size(px(10.5))
                                        .flex_shrink_0()
                                        .text_color(theme.accent_text()),
                                )
                                .child(format_group_forward_count(item.shared_forward_count)),
                        )
                }),
        );

    let more_menu = is_named.then(|| {
        let trigger_key = item.key.clone();
        let menu_key = item.key.clone();
        let menu_app = app_weak.clone();

        div()
            .absolute()
            .top(px(5.0))
            .right(px(5.0))
            .occlude()
            .child(
                small_icon_button(
                    SharedString::from(format!("connection-group-menu-{trigger_key}")),
                    IconName::Ellipsis,
                    tr("分组操作"),
                )
                .w(px(22.0))
                .h(px(22.0))
                .disabled(busy)
                .text_color(if selected {
                    theme.accent_text()
                } else {
                    theme.secondary_text()
                })
                .tint(
                    if selected {
                        theme.surface
                    } else {
                        theme.surface_hover
                    },
                    if selected {
                        theme.accent_text()
                    } else {
                        theme.text
                    },
                )
                .when(!selected, |btn| {
                    btn.opacity(0.5)
                        .group_hover("connection-group-row", |el| el.opacity(1.0))
                        .focus_visible(|el| el.opacity(1.0))
                })
                .dropdown_menu_with_anchor(
                    Anchor::TopRight,
                    move |menu, window, cx| {
                        let app_edit = menu_app.clone();
                        let app_del = menu_app.clone();
                        let rename_key = menu_key.clone();
                        let delete_key = menu_key.clone();
                        group_color::submenu(menu, menu_key.clone(), busy, window, cx)
                            .separator()
                            .item(
                                PopupMenuItem::new(tr("编辑"))
                                    .icon(Icon::new(IconName::Pencil))
                                    .disabled(busy)
                                    .on_click(move |_, window, cx| {
                                        let _ = app_edit.update(cx, |app, cx| {
                                            app.handle_connection_action(
                                                ConnectionAction::OpenRenameGroup(
                                                    rename_key.clone(),
                                                ),
                                                window,
                                                cx,
                                            );
                                        });
                                    }),
                            )
                            .item(
                                PopupMenuItem::new(tr("删除"))
                                    .icon(Icon::new(IconName::Trash))
                                    .danger()
                                    .disabled(busy)
                                    .on_click(move |_, window, cx| {
                                        let _ = app_del.update(cx, |app, cx| {
                                            app.handle_connection_action(
                                                ConnectionAction::DeleteGroup(delete_key.clone()),
                                                window,
                                                cx,
                                            );
                                        });
                                    }),
                            )
                    },
                ),
            )
    });

    let ctx_app = app_weak;
    let ctx_key = item.key;

    div()
        .group("connection-group-row")
        .flex_shrink_0()
        .relative()
        .rounded(px(7.0))
        .border_1()
        .when(selected, |el| {
            el.bg(theme.primary_soft)
                .border_color(theme.primary.opacity(0.22))
        })
        .when(!selected, |el| {
            el.border_color(gpui_kit::transparent_black())
                .hover(|s| s.bg(theme.surface_hover))
        })
        .child(body)
        .children(more_menu)
        .context_menu(move |menu, window, cx| {
            let app_new = ctx_app.clone();
            let app_pf = ctx_app.clone();
            let key_new = ctx_key.clone();
            let key_pf = ctx_key.clone();
            let mut menu = menu
                .item(
                    PopupMenuItem::new(tr("在此分组新建连接"))
                        .icon(Icon::new(IconName::Plus))
                        .disabled(busy)
                        .on_click(move |_, window, cx| {
                            let _ = app_new.update(cx, |app, cx| {
                                app.handle_connection_action(
                                    ConnectionAction::NewInGroup(key_new.clone()),
                                    window,
                                    cx,
                                );
                            });
                        }),
                )
                .item(
                    PopupMenuItem::new(tr("新建共享转发"))
                        .icon(Icon::new(IconName::ArrowLeftRight))
                        .disabled(busy)
                        .on_click(move |_, window, cx| {
                            let _ = app_pf.update(cx, |app, cx| {
                                app.handle_connection_action(
                                    ConnectionAction::NewSharedForward(key_pf.clone()),
                                    window,
                                    cx,
                                );
                            });
                        }),
                );
            if !ctx_key.is_empty() {
                let app_rename = ctx_app.clone();
                let app_del = ctx_app.clone();
                let key_rename = ctx_key.clone();
                let key_del = ctx_key.clone();
                menu = menu.separator().item(
                    PopupMenuItem::new(tr("编辑"))
                        .icon(Icon::new(IconName::Pencil))
                        .disabled(busy)
                        .on_click(move |_, window, cx| {
                            let _ = app_rename.update(cx, |app, cx| {
                                app.handle_connection_action(
                                    ConnectionAction::OpenRenameGroup(key_rename.clone()),
                                    window,
                                    cx,
                                );
                            });
                        }),
                );
                menu = group_color::submenu(menu, ctx_key.clone(), busy, window, cx)
                    .separator()
                    .item(
                        PopupMenuItem::new(tr("删除"))
                            .icon(Icon::new(IconName::Trash))
                            .danger()
                            .disabled(busy)
                            .on_click(move |_, window, cx| {
                                let _ = app_del.update(cx, |app, cx| {
                                    app.handle_connection_action(
                                        ConnectionAction::DeleteGroup(key_del.clone()),
                                        window,
                                        cx,
                                    );
                                });
                            }),
                    );
            }
            menu
        })
        .into_any_element()
}

fn render_group_jump_host_picker(
    group: &str,
    connections: &[Connection],
    group_jump_hosts: &BTreeMap<String, String>,
    busy: bool,
    theme: &KunTheme,
    cx: &mut Context<KunTerminalApp>,
) -> AnyElement {
    let group_key = group.to_owned();
    let current_id = group_jump_hosts
        .get(group)
        .map(String::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let current_conn = current_id
        .as_deref()
        .and_then(|id| connections.iter().find(|c| c.id.trim() == id));
    let bound_name = current_conn.map(conn_short_label);

    let trigger_label = match &bound_name {
        Some(name) => format!("{}：{}", tr("默认跳板机"), name),
        None => format!("{}：{}", tr("默认跳板机"), tr("直连")),
    };

    if busy {
        return div()
            .h(px(26.0))
            .px(px(10.0))
            .rounded(px(6.0))
            .bg(theme.canvas)
            .border_1()
            .border_color(theme.line)
            .opacity(0.55)
            .flex()
            .items_center()
            .gap(px(5.0))
            .text_xs()
            .text_color(theme.secondary_text())
            .child(Icon::new(IconName::CornerDownRight).size(px(12.0)))
            .child(trigger_label)
            .into_any_element();
    }

    let is_bound = bound_name.is_some();
    let trigger_theme = theme.clone();
    let trigger_text = trigger_label.clone();
    let picker_theme = theme.clone();
    let all_conns = connections.to_vec();
    let jump_map = group_jump_hosts.clone();
    let app_weak = cx.weak_entity();

    Popover::new(SharedString::from(format!("group-jh-picker-{group_key}")))
        .anchor(Anchor::TopLeft)
        .offset(px(4.0))
        .trigger_with(move |open, _, _| {
            div()
                .id("connection-group-jh-trigger")
                .h(px(26.0))
                .px(px(9.0))
                .rounded(px(6.0))
                .cursor_pointer()
                .bg(if is_bound || open {
                    trigger_theme.primary_soft
                } else {
                    trigger_theme.canvas
                })
                .border_1()
                .border_color(if open {
                    trigger_theme.primary
                } else if is_bound {
                    trigger_theme.primary.opacity(0.32)
                } else {
                    trigger_theme.line
                })
                .hover(|s| {
                    s.border_color(trigger_theme.primary)
                        .bg(trigger_theme.surface_hover)
                })
                .flex()
                .items_center()
                .gap(px(5.0))
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(if is_bound || open {
                    trigger_theme.accent_text()
                } else {
                    trigger_theme.secondary_text()
                })
                .child(Icon::new(IconName::CornerDownRight).size(px(12.0)))
                .child(
                    div()
                        .max_w(px(220.0))
                        .truncate()
                        .child(trigger_text.clone()),
                )
                .child(
                    Icon::new(if open {
                        IconName::ChevronUp
                    } else {
                        IconName::ChevronDown
                    })
                    .size(px(12.0)),
                )
                .into_any_element()
        })
        .content(move |_, _, cx| {
            let popover = cx.weak_entity();
            let ssh_candidates: Vec<&Connection> = marks::ordered(&all_conns)
                .into_iter()
                .filter(|c| !c.id.is_empty() && is_ssh_capable(c))
                .collect();

            let mut list = div()
                .id("connection-group-jh-list")
                .max_h(px(240.0))
                .overflow_y_scrollbar()
                .p(px(4.0))
                .flex()
                .flex_col()
                .gap(px(2.0));

            let is_direct = current_id.is_none();
            let pop_direct = popover.clone();
            let app_direct = app_weak.clone();
            let grp_direct = group_key.clone();
            list = list.child(
                div()
                    .id("group-jh-opt-direct")
                    .px(px(8.0))
                    .py(px(6.0))
                    .rounded(px(5.0))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .when(is_direct, |el| el.bg(picker_theme.primary_soft))
                    .when(!is_direct, |el| {
                        el.hover(|s| s.bg(picker_theme.surface_hover))
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .font_weight(if is_direct {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(if is_direct {
                                picker_theme.accent_text()
                            } else {
                                picker_theme.text
                            })
                            .child(tr("直连（不使用分组跳板机）")),
                    )
                    .when(is_direct, |el| {
                        el.child(
                            Icon::new(IconName::Check)
                                .size(px(12.5))
                                .text_color(picker_theme.accent_text()),
                        )
                    })
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        let _ = pop_direct.update(cx, |pop, cx| pop.dismiss(window, cx));
                        let _ = app_direct.update(cx, |app, cx| {
                            app.handle_connection_action(
                                ConnectionAction::SetGroupJumpHost(grp_direct.clone(), None),
                                window,
                                cx,
                            );
                        });
                    }),
            );

            if ssh_candidates.is_empty() {
                list = list.child(
                    div()
                        .px(px(10.0))
                        .py(px(14.0))
                        .text_center()
                        .text_xs()
                        .text_color(picker_theme.secondary_text())
                        .child(tr("暂无可作为跳板机的 SSH 连接，请先新建 SSH 连接。")),
                );
            } else {
                for (idx, cand) in ssh_candidates.iter().enumerate() {
                    let is_selected = current_id.as_deref() == Some(cand.id.as_str());
                    let cycle =
                        would_create_cycle_for_group(&group_key, &cand.id, &all_conns, &jump_map);
                    let upstream = resolve_jump_chain(cand, &all_conns, &jump_map)
                        .ok()
                        .filter(|c| !c.hops.is_empty());
                    let port = if cand.port > 0 { cand.port } else { 22 };
                    let sub = if cycle {
                        tr("会形成循环引用，不可选").to_owned()
                    } else if let Some(ch) = upstream {
                        let via = ch
                            .hops
                            .iter()
                            .map(conn_short_label)
                            .collect::<Vec<_>>()
                            .join(" → ");
                        format!("{}：{via}", tr("上级链"))
                    } else {
                        format!("{}@{}:{port}", cand.username, cand.host)
                    };
                    let pop_pick = popover.clone();
                    let app_pick = app_weak.clone();
                    let grp_pick = group_key.clone();
                    let next_id = cand.id.clone();

                    list = list.child(
                        div()
                            .id(SharedString::from(format!("group-jh-opt-{idx}")))
                            .px(px(8.0))
                            .py(px(6.0))
                            .rounded(px(5.0))
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .when(is_selected, |el| el.bg(picker_theme.primary_soft))
                            .when(cycle, |el| el.opacity(0.45))
                            .when(!is_selected && !cycle, |el| {
                                el.cursor_pointer()
                                    .hover(|s| s.bg(picker_theme.surface_hover))
                            })
                            .when(!cycle, |el| {
                                el.on_click(move |_, window, cx| {
                                    cx.stop_propagation();
                                    let _ = pop_pick.update(cx, |pop, cx| pop.dismiss(window, cx));
                                    let _ = app_pick.update(cx, |app, cx| {
                                        app.handle_connection_action(
                                            ConnectionAction::SetGroupJumpHost(
                                                grp_pick.clone(),
                                                Some(next_id.clone()),
                                            ),
                                            window,
                                            cx,
                                        );
                                    });
                                })
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(1.0))
                                    .child(
                                        div()
                                            .truncate()
                                            .text_xs()
                                            .font_weight(if is_selected {
                                                FontWeight::SEMIBOLD
                                            } else {
                                                FontWeight::MEDIUM
                                            })
                                            .text_color(if is_selected {
                                                picker_theme.accent_text()
                                            } else {
                                                picker_theme.text
                                            })
                                            .child(conn_short_label(cand)),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(10.5))
                                            .text_color(if cycle {
                                                picker_theme.error_text()
                                            } else {
                                                picker_theme.secondary_text()
                                            })
                                            .child(sub),
                                    ),
                            )
                            .when(is_selected, |el| {
                                el.child(
                                    Icon::new(IconName::Check)
                                        .size(px(12.5))
                                        .text_color(picker_theme.accent_text()),
                                )
                            }),
                    );
                }
            }

            let title = if crate::i18n::english() {
                format!("Default jump host for “{group_key}”")
            } else {
                format!("为「{group_key}」设置默认跳板机")
            };
            let panel = div()
                .id("connection-group-jh-panel")
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .w(px(276.0))
                .rounded(px(8.0))
                .bg(picker_theme.surface)
                .border_1()
                .border_color(picker_theme.line)
                .flex()
                .flex_col()
                .child(
                    div()
                        .px(px(10.0))
                        .py(px(7.0))
                        .border_b_1()
                        .border_color(picker_theme.line_soft)
                        .text_size(px(11.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(picker_theme.secondary_text())
                        .child(title),
                )
                .child(list);
            enter_floating_popover(panel, "connection-group-jh-enter", cx)
        })
        .into_any_element()
}

fn render_group_shared_forwards_strip(
    group_key: &str,
    shared_rules: &[&PortForwardRule],
    group_jump_name: Option<&str>,
    busy: bool,
    theme: &KunTheme,
    cx: &mut Context<KunTerminalApp>,
) -> AnyElement {
    let app_weak = cx.weak_entity();
    let add_group = group_key.to_owned();
    div()
        .px(px(20.0))
        .py(px(9.0))
        .flex_shrink_0()
        .bg(theme.surface)
        .border_b_1()
        .border_color(theme.line_soft)
        .flex()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .flex_wrap()
                .gap(px(6.0))
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.muted_strong)
                        .child(
                            Icon::new(IconName::ArrowLeftRight)
                                .size(px(13.0))
                                .text_color(theme.accent_text()),
                        )
                        .child(tr("分组共享转发")),
                )
                .when(shared_rules.is_empty(), |el| {
                    el.child(
                        div()
                            .text_xs()
                            .text_color(theme.secondary_text())
                            .child(tr("暂无共享规则，创建后将自动应用于此分组下的 SSH 连接")),
                    )
                })
                .children(shared_rules.iter().map(|rule| {
                    let rule_edit = (*rule).clone();
                    let rule_del = (*rule).clone();
                    let rule_menu_edit = (*rule).clone();
                    let rule_menu_del = (*rule).clone();
                    let menu_app = app_weak.clone();
                    let dir_badge = match rule.direction {
                        PortForwardDirection::Local => "-L",
                        PortForwardDirection::Remote => "-R",
                    };
                    let summary = cx
                        .try_global::<crate::persistence::DesktopRuntime>()
                        .map(|rt| rt.port_forwards.rule_summary(&rule.id))
                        .unwrap_or_default();
                    let status_dot_color = shared_forward_status_color(summary, theme);
                    div()
                        .group("shared-pf-chip")
                        .rounded(px(5.0))
                        .bg(theme.canvas)
                        .border_1()
                        .border_color(theme.line_soft)
                        .hover(|el| {
                            el.border_color(theme.primary)
                                .bg(theme.primary_soft.opacity(0.55))
                        })
                        .flex()
                        .items_center()
                        .child(
                            div()
                                .id(SharedString::from(format!("group-shared-pf-{}", rule.id)))
                                .pl(px(7.0))
                                .pr(px(4.0))
                                .py(px(2.0))
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .text_xs()
                                .when_some(status_dot_color, |el, dot_color| {
                                    el.child(
                                        div()
                                            .size(px(6.0))
                                            .rounded_full()
                                            .flex_shrink_0()
                                            .bg(dot_color),
                                    )
                                })
                                .child(
                                    div()
                                        .font_family("monospace")
                                        .text_size(px(10.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.accent_text())
                                        .child(dir_badge),
                                )
                                .child(
                                    div()
                                        .max_w(px(150.0))
                                        .truncate()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.text)
                                        .child(rule.name.clone()),
                                )
                                .when_some(
                                    format_shared_forward_port_badge(rule),
                                    |el, port_badge| {
                                        el.child(
                                            div()
                                                .font_family("monospace")
                                                .text_size(px(11.0))
                                                .text_color(theme.secondary_text())
                                                .child(port_badge),
                                        )
                                    },
                                )
                                .on_click(cx.listener(move |app, _, window, cx| {
                                    app.handle_connection_action(
                                        ConnectionAction::EditSharedForward(rule_edit.clone()),
                                        window,
                                        cx,
                                    );
                                })),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!(
                                    "group-shared-pf-del-{}",
                                    rule.id
                                )))
                                .mr(px(3.0))
                                .size(px(16.0))
                                .rounded(px(3.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_color(theme.secondary_text())
                                .opacity(0.4)
                                .group_hover("shared-pf-chip", |el| el.opacity(1.0))
                                .when(!busy, |el| {
                                    el.cursor_pointer()
                                        .hover(|s| {
                                            s.bg(theme.danger_soft).text_color(theme.error_text())
                                        })
                                        .on_click(cx.listener(move |app, _, window, cx| {
                                            app.handle_connection_action(
                                                ConnectionAction::DeleteSharedForward(
                                                    rule_del.clone(),
                                                ),
                                                window,
                                                cx,
                                            );
                                        }))
                                })
                                .child(Icon::new(IconName::X).size(px(10.5))),
                        )
                        .context_menu(move |menu, _, _| {
                            let app_e = menu_app.clone();
                            let app_d = menu_app.clone();
                            let edit_r = rule_menu_edit.clone();
                            let del_r = rule_menu_del.clone();
                            menu.item(
                                PopupMenuItem::new(tr("编辑"))
                                    .icon(Icon::new(IconName::Pencil))
                                    .disabled(busy)
                                    .on_click(move |_, window, cx| {
                                        let _ = app_e.update(cx, |app, cx| {
                                            app.handle_connection_action(
                                                ConnectionAction::EditSharedForward(edit_r.clone()),
                                                window,
                                                cx,
                                            );
                                        });
                                    }),
                            )
                            .item(
                                PopupMenuItem::new(tr("删除"))
                                    .icon(Icon::new(IconName::Trash))
                                    .danger()
                                    .disabled(busy)
                                    .on_click(move |_, window, cx| {
                                        let _ = app_d.update(cx, |app, cx| {
                                            app.handle_connection_action(
                                                ConnectionAction::DeleteSharedForward(
                                                    del_r.clone(),
                                                ),
                                                window,
                                                cx,
                                            );
                                        });
                                    }),
                            )
                        })
                })),
        )
        .when(
            !shared_rules.is_empty() && group_jump_name.is_some(),
            |el| {
                let jh_name = group_jump_name.unwrap_or_default();
                let note = if crate::i18n::english() {
                    format!("Via “{jh_name}”")
                } else {
                    format!("将经由「{jh_name}」转发")
                };
                el.child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .text_size(px(11.0))
                        .text_color(theme.accent_text())
                        .child(Icon::new(IconName::CornerDownRight).size(px(11.5)))
                        .child(note),
                )
            },
        )
        .child(
            micro_button("connection-group-add-pf", tr("新建共享转发"))
                .h(px(24.0))
                .px(px(8.0))
                .rounded(px(5.0))
                .outline()
                .border_color(theme.line)
                .text_color(theme.accent_text())
                .tint(theme.primary_soft, theme.accent_text())
                .icon(IconName::Plus)
                .disabled(busy)
                .on_click(cx.listener(move |app, _, window, cx| {
                    app.handle_connection_action(
                        ConnectionAction::NewSharedForward(add_group.clone()),
                        window,
                        cx,
                    );
                })),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_connection_row(
    conn: &Connection,
    settings: &kun_proto::Settings,
    index: usize,
    drag: &drag::Sources,
    all_connections: &[Connection],
    group_jump_hosts: &BTreeMap<String, String>,
    show_group_badge: bool,
    _available_groups: &[String],
    connected: bool,
    connecting: bool,
    busy: bool,
    state: &ConnectionUi,
    theme: &KunTheme,
    cx: &Context<KunTerminalApp>,
) -> AnyElement {
    use columns::Field;

    let cols = &state.columns;
    let busy = busy || connecting;
    let ftp = is_ftp(conn);
    let protocol = if ftp { "FTP" } else { "SSH" };
    let port = columns::port(conn);
    let status_color = if connected {
        theme.accent_text()
    } else {
        theme.muted
    };
    let auth = columns::auth(conn);
    let deps = bastion_dependents(&conn.id, all_connections, group_jump_hosts);
    let jump_cell: AnyElement = if ftp || !cols.visible(Field::Jump) {
        div().text_color(theme.muted).child("—").into_any_element()
    } else {
        match resolve_jump_chain(conn, all_connections, group_jump_hosts) {
            Err(err) => {
                let err_tip = err.to_user_message();
                div()
                    .id(SharedString::from(format!(
                        "connection-jump-err-{}",
                        conn.id
                    )))
                    .max_w_full()
                    .px(px(6.0))
                    .py(px(2.0))
                    .rounded(px(4.0))
                    .bg(theme.danger_soft)
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.error_text())
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .tooltip(move |window, cx| Tooltip::new(err_tip.clone()).build(window, cx))
                    .child(Icon::new(IconName::CircleAlert).size(px(11.0)))
                    .child(div().truncate().child(tr("链路异常")))
                    .into_any_element()
            }
            Ok(chain) if chain.hops.is_empty() => div()
                .text_size(px(11.5))
                .text_color(theme.secondary_text())
                .child(tr("直连"))
                .into_any_element(),
            Ok(chain) => {
                let last_name = conn_short_label(chain.hops.last().expect("non-empty hops"));
                let label = if chain.hops.len() > 1 {
                    format!("{last_name} +{}", chain.hops.len() - 1)
                } else {
                    last_name
                };
                let tip = format_chain_arrow_label(&chain.hops, &conn_short_label(conn));
                let (bg, fg) = if chain.inherited_from_group {
                    (theme.primary_soft, theme.accent_text())
                } else {
                    (theme.warning_soft, theme.warning_text())
                };
                div()
                    .id(SharedString::from(format!(
                        "connection-jump-cell-{}",
                        conn.id
                    )))
                    .max_w_full()
                    .px(px(6.0))
                    .py(px(2.0))
                    .rounded(px(4.0))
                    .bg(bg)
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(fg)
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    .child(
                        Icon::new(IconName::CornerDownRight)
                            .size(px(11.0))
                            .flex_shrink_0(),
                    )
                    .child(div().truncate().child(label))
                    .into_any_element()
            }
        }
    };

    let app_menu = cx.weak_entity();
    let id = conn.id.clone();
    let open_id = conn.id.clone();
    let menu_id = conn.id.clone();
    let selected = state.selected.contains(&conn.id);
    let mut tag_badges: Vec<AnyElement> = Vec::new();
    if conn.marks.production {
        tag_badges.push(marks::production_badge(
            format!("prod-row-{}", conn.id),
            theme,
        ));
    }
    if kun_core::mcp::shared(conn, settings) {
        tag_badges.push(organize::mcp_badge(conn, settings, theme));
    }
    if !conn.imported_from.trim().is_empty() {
        tag_badges.push(
            div()
                .flex_shrink_0()
                .px(px(5.0))
                .py(px(1.0))
                .rounded(px(3.0))
                .bg(theme.primary_soft)
                .text_size(px(10.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.accent_text())
                .child(tr("最近导入"))
                .into_any_element(),
        );
    }
    if conn.needs_credentials {
        tag_badges.push(
            div()
                .flex_shrink_0()
                .px(px(5.0))
                .py(px(1.0))
                .rounded(px(3.0))
                .bg(theme.warning_soft)
                .text_size(px(10.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.warning_text())
                .child(tr("待补充凭据"))
                .into_any_element(),
        );
    }
    if show_group_badge {
        tag_badges.push(
            div()
                .max_w(px(112.0))
                .truncate()
                .px(px(5.0))
                .py(px(1.0))
                .rounded(px(3.0))
                .bg(theme.muted_soft)
                .text_size(px(10.5))
                .text_color(theme.secondary_text())
                .child(group_label(group_name(conn)).to_owned())
                .into_any_element(),
        );
    }
    if !deps.is_empty() {
        let tip = format_bastion_dependents_summary(&deps);
        let count = deps.target_count();
        tag_badges.push(
            div()
                .id(SharedString::from(format!(
                    "connection-bastion-badge-{}",
                    conn.id
                )))
                .flex_shrink_0()
                .px(px(5.0))
                .py(px(1.0))
                .rounded(px(3.0))
                .bg(theme.surface_strong)
                .text_size(px(10.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.muted_strong)
                .flex()
                .items_center()
                .gap(px(3.0))
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .child(Icon::new(IconName::CornerDownRight).size(px(10.0)))
                .child(format!("{} · {count}", tr("跳板")))
                .into_any_element(),
        );
    }

    let connect = if connected {
        dispatch_button(
            icon_button("disconnect", IconName::Power, tr("断开"))
                .bg(theme.danger_soft)
                .text_color(theme.error_text())
                .tint(theme.error_text(), theme.danger_foreground()),
            ConnectionAction::Disconnect(id.clone()),
            cx,
        )
    } else {
        dispatch_button(
            icon_button("connect", IconName::Play, tr("连接"))
                .bg(theme.primary_soft)
                .text_color(theme.accent_text())
                .tint(theme.primary, theme.text_inverse),
            ConnectionAction::Run(id.clone(), SshOperation::Connect),
            cx,
        )
    };
    table_line(theme)
        .id(SharedString::from(format!("connection-{}", conn.id)))
        .map(|el| drag.row_target(el, conn, index, busy, theme, cx))
        .group("connection-row")
        // Row buttons can focus a new terminal or dialog. Only bare table
        // space should run the outer clear-selection / focus handler.
        .on_click(|_, _, cx| cx.stop_propagation())
        .h(px(if cols.compact { 44.0 } else { 66.0 }))
        .flex_shrink_0()
        .when(selected, |el| el.bg(theme.primary_soft))
        .when(!selected, |el| el.hover(|el| el.bg(theme.surface_hover)))
        .child(columns::row_checkbox(conn, selected, theme, cx))
        .child(
            div()
                .id(SharedString::from(format!("connection-open-{}", conn.id)))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .when(!busy, |el| drag.row_source(el, conn, selected, theme))
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .items_center()
                .test_support()
                .on_click(cx.listener(move |app, event: &ClickEvent, window, cx| {
                    app.click_connection(&open_id, event, busy, window, cx);
                    cx.stop_propagation();
                }))
                .child(
                    cols.identity()
                        .id(SharedString::from(format!(
                            "connection-identity-{}",
                            conn.id
                        )))
                        .flex()
                        .flex_col()
                        .gap(px(if cols.compact { 0.0 } else { 3.0 }))
                        .when(cols.compact, |el| el.line_height(px(16.0)))
                        .tooltip({
                            let label =
                                format!("{} · {}@{}:{port}", conn.name, conn.username, conn.host);
                            move |window, cx| Tooltip::new(label.clone()).build(window, cx)
                        })
                        .test_support()
                        .child(
                            div()
                                .min_w_0()
                                .map(|el| {
                                    if cols.compact {
                                        el.text_xs()
                                    } else {
                                        el.text_sm()
                                    }
                                })
                                .font_weight(FontWeight::SEMIBOLD)
                                .truncate()
                                .child(conn.name.clone()),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .text_color(theme.secondary_text())
                                .child(format!("{}@{}", conn.username, conn.host)),
                        ),
                )
                .children(cols.cell(Field::Tags, |cell| {
                    let cell = cell
                        .id(SharedString::from(format!("connection-tags-{}", conn.id)))
                        .test_support()
                        .flex()
                        .items_center();
                    if tag_badges.is_empty() {
                        cell.text_color(theme.muted).child("—")
                    } else {
                        cell.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .flex_wrap()
                                .gap(px(if cols.compact { 3.0 } else { 4.0 }))
                                .children(tag_badges),
                        )
                    }
                }))
                .children(cols.cell(Field::Port, |cell| {
                    cell.id(SharedString::from(format!("connection-port-{}", conn.id)))
                        .test_support()
                        .truncate()
                        .child(format!("{protocol} · {port}"))
                }))
                .children(cols.cell(Field::Jump, |cell| {
                    cell.flex().items_center().child(jump_cell)
                }))
                .children(cols.cell(Field::Auth, |cell| {
                    cell.truncate().text_color(theme.muted_strong).child(auth)
                }))
                .children(cols.cell(Field::Recent, |cell| {
                    let stamp = marks::recent_sort_key(&conn.last_connected);
                    let display = if stamp.is_empty() {
                        "—"
                    } else {
                        stamp.get(..16).unwrap_or(stamp)
                    };
                    cell.id(SharedString::from(format!("connection-recent-{}", conn.id)))
                        .truncate()
                        .text_color(theme.secondary_text())
                        .when(stamp.len() > display.len(), |el| {
                            let exact = stamp.to_owned();
                            el.tooltip(move |window, cx| {
                                Tooltip::new(exact.clone()).build(window, cx)
                            })
                        })
                        .child(display.to_owned())
                }))
                .children(cols.cell(Field::Status, |cell| {
                    cell.flex()
                        .items_center()
                        .gap(px(6.0))
                        .when(connecting, |el| {
                            el.child(
                                Spinner::new()
                                    .with_size(px(12.0))
                                    .color(theme.warning_text()),
                            )
                            .child(crate::i18n::tr("连接中..."))
                        })
                        .when(!connecting, |el| {
                            el.child(div().size(px(6.0)).rounded_full().bg(status_color))
                                .child(if connected {
                                    crate::i18n::tr("已连接")
                                } else {
                                    crate::i18n::tr("未连接")
                                })
                        })
                })),
        )
        .child(
            div()
                .w(px(actions_width()))
                .flex_shrink_0()
                .flex()
                .justify_end()
                .items_center()
                .gap(px(4.0))
                .child(connect.disabled(busy))
                .child(
                    dispatch_button(
                        icon_button("test", IconName::FlaskConical, tr("测试连接")),
                        ConnectionAction::Run(conn.id.clone(), SshOperation::Test),
                        cx,
                    )
                    .disabled(busy),
                )
                .child(
                    dispatch_button(
                        icon_button("edit", IconName::Pencil, tr("编辑连接")),
                        ConnectionAction::Edit(conn.id.clone()),
                        cx,
                    )
                    .disabled(busy),
                )
                .child(
                    dispatch_button(
                        icon_button("duplicate", IconName::Copy, tr("复制连接配置")),
                        ConnectionAction::Duplicate(conn.id.clone()),
                        cx,
                    )
                    .disabled(busy),
                )
                .child(
                    dispatch_button(
                        icon_button("delete", IconName::Trash, tr("删除连接"))
                            .text_color(theme.secondary_text())
                            .tint(theme.danger_soft, theme.error_text()),
                        ConnectionAction::Delete(conn.id.clone()),
                        cx,
                    )
                    .disabled(busy),
                ),
        )
        .context_menu(move |menu, window, cx| {
            organize::context_menu(menu, &app_menu, &menu_id, connected, busy, window, cx)
        })
        .into_any_element()
}

fn table_line(theme: &KunTheme) -> gpui_kit::Div {
    div()
        .px(px(20.0))
        .flex()
        .items_center()
        .text_xs()
        .text_color(theme.text)
        .border_b_1()
        .border_color(theme.line)
}

pub(crate) fn render_connection_modal(
    state: &ConnectionUi,
    existing_groups: &[String],
    all_connections: &[Connection],
    group_jump_hosts: &BTreeMap<String, String>,
    theme: &KunTheme,
    cx: &mut Context<KunTerminalApp>,
) -> Option<AnyElement> {
    let dialog_width = if state.confirmation.is_none() && state.group_editor.is_some() {
        px(420.0)
    } else {
        px(540.0)
    };
    let (title, body, footer) = match &state.confirmation {
        Some(ConnectionConfirmation::Delete {
            connection,
            active,
            dependents,
        }) => {
            let body = div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(if crate::i18n::english() {
                    format!("Delete the connection profile “{}”?", connection.name)
                } else {
                    format!("确认删除「{}」的连接配置？", connection.name)
                })
                .when(*active, |el| {
                    el.child(
                        div()
                            .text_color(theme.muted)
                            .child(crate::i18n::tr("该配置的活动会话也会断开。")),
                    )
                })
                .when(!dependents.is_empty(), |el| {
                    el.child(
                        div()
                            .p(px(10.0))
                            .rounded(px(6.0))
                            .bg(theme.warning_soft)
                            .text_xs()
                            .text_color(theme.warning_text())
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(tr("注意：该连接正被用作跳板机")),
                            )
                            .when(!dependents.groups.is_empty(), |box_el| {
                                let msg = if crate::i18n::english() {
                                    format!(
                                        "· Default jump host will be cleared for group(s): {}",
                                        dependents.groups.join(", ")
                                    )
                                } else {
                                    format!(
                                        "· 以下分组将清除默认跳板机：{}",
                                        dependents.groups.join("、")
                                    )
                                };
                                box_el.child(msg)
                            })
                            .when(!dependents.affected_connection_names.is_empty(), |box_el| {
                                let msg = if crate::i18n::english() {
                                    format!(
                                        "· Affected connection(s) will fall back to direct: {}",
                                        dependents.affected_connection_names.join(", ")
                                    )
                                } else {
                                    format!(
                                        "· 以下受影响连接（指定跳板回退直连）：{}",
                                        dependents.affected_connection_names.join("、")
                                    )
                                };
                                box_el.child(msg)
                            }),
                    )
                });
            (
                crate::i18n::tr("删除连接"),
                body.into_any_element(),
                confirmation_footer(crate::i18n::tr("删除连接"), true, cx),
            )
        }
        Some(ConnectionConfirmation::DeleteGroup {
            name,
            connection_count,
            shared_forward_count,
            jump_host_name,
        }) => {
            let body = div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(if crate::i18n::english() {
                    format!("Delete group “{name}”?")
                } else {
                    format!("确认删除分组「{name}」？")
                })
                .when(*connection_count > 0, |el| {
                    let msg = if crate::i18n::english() {
                        format!(
                            "{connection_count} connection(s) in this group will be moved to “Default” (not deleted)."
                        )
                    } else {
                        format!(
                            "该分组下的 {connection_count} 个连接将自动移回「默认」分组（不会删除连接）。"
                        )
                    };
                    el.child(div().text_xs().text_color(theme.secondary_text()).child(msg))
                })
                .when_some(jump_host_name.clone(), |el, jh_name| {
                    let msg = if crate::i18n::english() {
                        format!("Default jump host binding “{jh_name}” on this group will be cleared.")
                    } else {
                        format!("将解除该分组绑定的默认跳板机：{jh_name}。")
                    };
                    el.child(div().text_xs().text_color(theme.warning_text()).child(msg))
                })
                .when(*shared_forward_count > 0, |el| {
                    let msg = if crate::i18n::english() {
                        format!(
                            "{shared_forward_count} shared port forward rule(s) bound to this group will also be deleted."
                        )
                    } else {
                        format!(
                            "同时将删除绑定到此分组的 {shared_forward_count} 条共享端口转发规则。"
                        )
                    };
                    el.child(div().text_xs().text_color(theme.warning_text()).child(msg))
                });
            (
                tr("删除分组"),
                body.into_any_element(),
                confirmation_footer(tr("删除分组"), true, cx),
            )
        }
        Some(ConnectionConfirmation::DeleteSharedForward { rule }) => {
            let grp = group_label(rule.group.trim());
            let body = div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(if crate::i18n::english() {
                    format!(
                        "Delete shared forward rule “{}”? It will be removed from all connections in group “{grp}”.",
                        rule.name
                    )
                } else {
                    format!(
                        "确定删除共享转发规则「{}」？分组「{grp}」下的所有连接将同步移除。",
                        rule.name
                    )
                });
            (
                tr("删除共享转发"),
                body.into_any_element(),
                confirmation_footer(tr("删除共享转发"), true, cx),
            )
        }
        Some(ConnectionConfirmation::HostKey { conflict, .. }) => {
            let changed = conflict.kind == HostKeyConflictKind::Mismatch;
            let title = if changed {
                crate::i18n::tr("SSH 主机指纹已变更")
            } else {
                crate::i18n::tr("确认 SSH 主机指纹")
            };
            let confirm = if changed {
                crate::i18n::tr("替换指纹并继续")
            } else {
                crate::i18n::tr("信任并继续")
            };
            (
                title,
                host_key_details(conflict, theme).into_any_element(),
                confirmation_footer(confirm, changed, cx),
            )
        }
        None => {
            if let Some(transfer) = &state.transfer {
                (
                    tr("导入 / 导出连接"),
                    connection_transfer_body(transfer, theme, cx).into_any_element(),
                    connection_transfer_footer(cx),
                )
            } else if let Some(group_editor) = &state.group_editor {
                let title = if group_editor.renaming.is_some() {
                    if crate::i18n::english() {
                        "Edit group"
                    } else {
                        "编辑分组"
                    }
                } else {
                    tr("新建分组")
                };
                (
                    title,
                    group_editor_body(group_editor, theme, cx).into_any_element(),
                    group_editor_footer(cx),
                )
            } else {
                let editor = state.editor.as_ref()?;
                let title = if editor.original.id.is_empty() {
                    crate::i18n::tr("新建 SSH 连接")
                } else {
                    crate::i18n::tr("编辑连接")
                };
                (
                    title,
                    editor_fields(
                        editor,
                        existing_groups,
                        all_connections,
                        group_jump_hosts,
                        state.progress,
                        theme,
                        cx,
                    )
                    .into_any_element(),
                    editor_footer(editor, state.progress, cx),
                )
            }
        }
    };

    Some(
        div()
            .id("connection-overlay")
            .absolute()
            .inset_0()
            .occlude()
            .bg(theme.overlay)
            .p(px(20.0))
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .id("connection-dialog")
                    .role(Role::Dialog)
                    .aria_label(title)
                    .w(dialog_width)
                    .max_w_full()
                    .max_h_full()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .bg(theme.surface)
                    .border_1()
                    .border_color(theme.line)
                    .rounded(px(10.0))
                    .capture_key_down(cx.listener(
                        |app, event: &gpui_kit::KeyDownEvent, window, cx| {
                            if event.keystroke.key == "escape" {
                                cx.stop_propagation();
                                app.handle_connection_action(ConnectionAction::Cancel, window, cx);
                            }
                        },
                    ))
                    .child(
                        div()
                            .px(px(18.0))
                            .py(px(12.0))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_between()
                            .border_b_1()
                            .border_color(theme.line_soft)
                            .child(
                                div()
                                    .text_base()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(title),
                            )
                            .child(
                                dispatch_button(
                                    icon_button("connection-close", IconName::X, tr("关闭")),
                                    ConnectionAction::Cancel,
                                    cx,
                                )
                                .disabled(state.progress.is_some()),
                            ),
                    )
                    .child(
                        div()
                            .id("connection-dialog-body")
                            .min_h_0()
                            .overflow_y_scroll()
                            .p(px(18.0))
                            .text_sm()
                            .child(body),
                    )
                    .child(
                        div()
                            .px(px(18.0))
                            .py(px(12.0))
                            .flex_shrink_0()
                            .border_t_1()
                            .border_color(theme.line_soft)
                            .child(footer),
                    )
                    .focus_trap("connection-dialog-focus", &state.modal_focus)
                    .map(|el| super::controls::enter_dialog(el, cx)),
            )
            .map(|el| enter_backdrop(el, "connection-overlay-enter", cx)),
    )
}

fn connection_transfer_body(
    transfer: &ConnectionTransfer,
    theme: &KunTheme,
    cx: &Context<KunTerminalApp>,
) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap(px(14.0))
        .child(
            div()
                .text_xs()
                .text_color(theme.secondary_text())
                .child(tr(
                    "支持 KunTerminal 导出 JSON、OpenSSH config、Xshell .xsh 文件或目录、Termius 导出 JSON。密码和私钥口令不会导出或导入。",
                )),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(tr("导入连接")),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(Input::new(&transfer.import_path).small()),
                        )
                        .child(dispatch_button(
                            compact_button("connection-import", tr("导入")).primary(),
                            ConnectionAction::ImportConnections,
                            cx,
                        )),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.secondary_text())
                        .child(tr("可填写文件，或填写包含 .xsh 会话文件的目录。")),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(tr("导出连接")),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(Input::new(&transfer.export_path).small()),
                        )
                        .child(dispatch_button(
                            compact_button("connection-export", tr("导出")).primary(),
                            ConnectionAction::ExportConnections,
                            cx,
                        )),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.secondary_text())
                        .child(tr("导出仅包含连接配置、分组与跳板关系，不包含密码、私钥口令和本机状态。")),
                ),
        )
        .children(render_feedback(
            "connection-transfer-feedback-enter",
            None,
            transfer.message.as_ref(),
            theme,
            cx,
        ))
}

fn connection_transfer_footer(cx: &mut Context<KunTerminalApp>) -> AnyElement {
    div()
        .flex()
        .justify_end()
        .child(dispatch_button(
            compact_button("connection-transfer-close", tr("关闭")),
            ConnectionAction::Cancel,
            cx,
        ))
        .into_any_element()
}

fn group_editor_body(
    editor: &GroupEditor,
    theme: &KunTheme,
    cx: &Context<KunTerminalApp>,
) -> impl IntoElement {
    let app = cx.weak_entity();
    let color = editor.color.unwrap_or_else(|| {
        group_color::current(editor.renaming.as_deref().unwrap_or_default(), cx)
    });
    let error_fb = editor.error.as_deref().map(|err| Feedback {
        success: false,
        message: err.into(),
    });
    div()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(field(tr("分组名称"), Input::new(&editor.name), theme))
        .child(group_color::palette(color, theme, move |choice, _, cx| {
            let _ = app.update(cx, |app, cx| {
                if let Some(editor) = app.connection_ui.group_editor.as_mut() {
                    editor.color = Some(choice);
                    cx.notify();
                }
            });
        }))
        .when(editor.renaming.is_some(), |el| {
            el.child(div().text_xs().text_color(theme.secondary_text()).child(tr(
                "重命名后，分组内所有连接、默认跳板机与共享端口转发规则将自动同步更新。",
            )))
        })
        .children(render_feedback(
            "group-editor-feedback-enter",
            None,
            error_fb.as_ref(),
            theme,
            cx,
        ))
}

fn group_editor_footer(cx: &mut Context<KunTerminalApp>) -> AnyElement {
    div()
        .flex()
        .justify_end()
        .items_center()
        .gap(px(8.0))
        .child(dispatch_button(
            action_button("group-editor-cancel", tr("取消")),
            ConnectionAction::Cancel,
            cx,
        ))
        .child(dispatch_button(
            action_button("group-editor-save", tr("保存")).primary(),
            ConnectionAction::SaveGroupDialog,
            cx,
        ))
        .into_any_element()
}

fn editor_fields(
    editor: &ConnectionEditor,
    existing_groups: &[String],
    all_connections: &[Connection],
    group_jump_hosts: &BTreeMap<String, String>,
    progress: Option<&'static str>,
    theme: &KunTheme,
    cx: &mut Context<KunTerminalApp>,
) -> impl IntoElement {
    let busy = progress.is_some();
    let input = |state| Input::new(state).disabled(busy);
    let bastion_deps = if editor.original.id.is_empty() {
        BastionDependents::default()
    } else {
        bastion_dependents(&editor.original.id, all_connections, group_jump_hosts)
    };
    let group_input = editor.group.clone();
    let group_options: Vec<String> = std::iter::once(String::new())
        .chain(existing_groups.iter().cloned())
        .collect();
    let group_picker: AnyElement = if busy {
        icon_button(
            "connection-editor-group-btn",
            IconName::ChevronDown,
            tr("选择已有分组"),
        )
        .disabled(true)
        .into_any_element()
    } else {
        let picker_theme = theme.clone();
        let trigger_theme = theme.clone();
        Popover::new("connection-editor-group-picker")
            .anchor(Anchor::TopRight)
            .offset(px(4.0))
            .trigger_with(move |open, _, _| {
                icon_button(
                    "connection-editor-group-btn",
                    if open {
                        IconName::ChevronUp
                    } else {
                        IconName::ChevronDown
                    },
                    tr("选择已有分组"),
                )
                .selected(open)
                .when(open, |btn| {
                    btn.bg(trigger_theme.surface_hover)
                        .text_color(trigger_theme.accent_text())
                })
                .into_any_element()
            })
            .content(move |_, _, cx| {
                let popover = cx.weak_entity();
                let current_val = group_input.read(cx).value().trim().to_owned();
                let mut rows = div()
                    .id("connection-editor-group-list")
                    .max_h(px(210.0))
                    .overflow_y_scrollbar()
                    .p(px(4.0))
                    .flex()
                    .flex_col()
                    .gap(px(2.0));
                for (idx, grp) in group_options.iter().enumerate() {
                    let is_selected = current_val == *grp;
                    let label = group_label(grp).to_owned();
                    let next_val = grp.clone();
                    let target_input = group_input.clone();
                    let pop_click = popover.clone();
                    rows = rows.child(
                        div()
                            .id(SharedString::from(format!(
                                "connection-editor-group-opt-{idx}"
                            )))
                            .px(px(8.0))
                            .py(px(6.0))
                            .rounded(px(5.0))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .when(is_selected, |el| el.bg(picker_theme.primary_soft))
                            .when(!is_selected, |el| {
                                el.hover(|s| s.bg(picker_theme.surface_hover))
                            })
                            .child(
                                Icon::new(if grp.is_empty() {
                                    IconName::Folder
                                } else {
                                    IconName::Layers
                                })
                                .size(px(12.5))
                                .flex_shrink_0()
                                .text_color(if is_selected {
                                    picker_theme.accent_text()
                                } else {
                                    picker_theme.secondary_text()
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
                                        picker_theme.accent_text()
                                    } else {
                                        picker_theme.text
                                    })
                                    .child(label),
                            )
                            .when(is_selected, |el| {
                                el.child(
                                    Icon::new(IconName::Check)
                                        .size(px(12.5))
                                        .flex_shrink_0()
                                        .text_color(picker_theme.accent_text()),
                                )
                            })
                            .on_click(move |_, window, cx| {
                                cx.stop_propagation();
                                target_input.update(cx, |input, cx| {
                                    input.set_value(next_val.clone(), window, cx);
                                });
                                let _ = pop_click.update(cx, |pop, cx| pop.dismiss(window, cx));
                            }),
                    );
                }

                let panel = div()
                    .id("connection-editor-group-panel")
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .w(px(210.0))
                    .rounded(px(8.0))
                    .bg(picker_theme.surface)
                    .border_1()
                    .border_color(picker_theme.line)
                    .child(rows);
                enter_floating_popover(panel, "connection-editor-group-panel-enter", cx)
            })
            .into_any_element()
    };
    let auth = |use_key, label, icon, id, cx: &mut Context<KunTerminalApp>| {
        let selected = editor.use_key == use_key;
        dispatch_button(
            toggle_button(id, label, selected, theme).icon(icon),
            ConnectionAction::SetKeyAuth(use_key),
            cx,
        )
        .disabled(busy)
    };

    let draft_group = editor.group.read(cx).value().trim().to_owned();
    let draft_name = editor.name.read(cx).value().trim().to_owned();
    let draft_host = editor.host.read(cx).value().trim().to_owned();
    let draft_port = editor
        .port
        .read(cx)
        .value()
        .trim()
        .parse::<i32>()
        .unwrap_or(22);
    let draft_is_ftp = is_ftp(&editor.original) || draft_port == 21;
    let draft_target_label = if !draft_name.is_empty() {
        draft_name
    } else if !draft_host.is_empty() {
        draft_host.clone()
    } else {
        tr("当前主机").to_owned()
    };
    let draft_conn = Connection {
        id: editor.original.id.clone(),
        name: draft_target_label.clone(),
        host: draft_host,
        port: draft_port,
        protocol: if draft_is_ftp { "ftp" } else { "ssh" }.into(),
        group: draft_group.clone(),
        jump_mode: editor.jump_mode,
        jump_host_id: editor.jump_host_id.clone(),
        ..Connection::default()
    };
    let group_jh_conn = if draft_group.is_empty() {
        None
    } else {
        group_jump_hosts
            .get(&draft_group)
            .and_then(|id| all_connections.iter().find(|c| c.id.trim() == id.trim()))
    };
    let inherit_label = match group_jh_conn {
        Some(jh) => format!("{} · {}", tr("跟随分组"), conn_short_label(jh)),
        None => tr("跟随分组").to_owned(),
    };
    let jump_mode_btn = |mode, label: String, id, cx: &mut Context<KunTerminalApp>| {
        let selected = editor.jump_mode == mode;
        dispatch_button(
            toggle_button(id, label, selected, theme),
            ConnectionAction::SetJumpMode(mode),
            cx,
        )
        .disabled(busy)
    };
    let custom_jump_section: AnyElement = if editor.jump_mode == JumpHostMode::Custom {
        let selected_jh = all_connections
            .iter()
            .find(|c| c.id.trim() == editor.jump_host_id.trim());
        let trigger_text = match selected_jh {
            Some(jh) => {
                let port = if jh.port > 0 { jh.port } else { 22 };
                format!(
                    "{} ({}@{}:{port})",
                    conn_short_label(jh),
                    jh.username,
                    jh.host
                )
            }
            None => tr("请选择 SSH 跳板机…").to_owned(),
        };
        let jump_picker: AnyElement = if busy {
            div()
                .h(px(32.0))
                .px(px(10.0))
                .rounded(px(6.0))
                .bg(theme.canvas)
                .border_1()
                .border_color(theme.line)
                .opacity(0.55)
                .flex()
                .items_center()
                .justify_between()
                .text_xs()
                .text_color(theme.secondary_text())
                .child(trigger_text)
                .child(Icon::new(IconName::ChevronDown).size(px(13.0)))
                .into_any_element()
        } else {
            let picker_theme = theme.clone();
            let trigger_theme = theme.clone();
            let trigger_label = trigger_text;
            let has_selected_jh = selected_jh.is_some();
            let draft_for_pop = draft_conn.clone();
            let all_conns = all_connections.to_vec();
            let jump_map = group_jump_hosts.clone();
            let current_jump_id = editor.jump_host_id.trim().to_owned();
            let app_weak = cx.weak_entity();
            Popover::new("connection-editor-jump-picker")
                .anchor(Anchor::TopLeft)
                .offset(px(4.0))
                .trigger_with(move |open, _, _| {
                    div()
                        .id("connection-editor-jump-btn")
                        .w_full()
                        .h(px(32.0))
                        .px(px(10.0))
                        .rounded(px(6.0))
                        .cursor_pointer()
                        .bg(trigger_theme.canvas)
                        .border_1()
                        .border_color(if open {
                            trigger_theme.primary
                        } else {
                            trigger_theme.line
                        })
                        .hover(|s| {
                            s.border_color(trigger_theme.primary)
                                .bg(trigger_theme.surface_hover)
                        })
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .text_xs()
                        .text_color(if has_selected_jh {
                            trigger_theme.text
                        } else {
                            trigger_theme.secondary_text()
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(trigger_label.clone()),
                        )
                        .child(
                            Icon::new(if open {
                                IconName::ChevronUp
                            } else {
                                IconName::ChevronDown
                            })
                            .size(px(13.0))
                            .text_color(trigger_theme.secondary_text()),
                        )
                        .into_any_element()
                })
                .content(move |_, _, cx| {
                    let popover = cx.weak_entity();
                    let self_id = draft_for_pop.id.trim().to_owned();
                    let candidates: Vec<&Connection> = marks::ordered(&all_conns)
                        .into_iter()
                        .filter(|c| !c.id.is_empty() && is_ssh_capable(c) && c.id != self_id)
                        .collect();
                    let mut rows = div()
                        .id("connection-editor-jump-list")
                        .max_h(px(210.0))
                        .overflow_y_scrollbar()
                        .p(px(4.0))
                        .flex()
                        .flex_col()
                        .gap(px(2.0));
                    if candidates.is_empty() {
                        rows = rows.child(
                            div()
                                .px(px(10.0))
                                .py(px(14.0))
                                .text_center()
                                .text_xs()
                                .text_color(picker_theme.secondary_text())
                                .child(tr("暂无其他可用的 SSH 连接，请先新建一个跳板机连接。")),
                        );
                    } else {
                        for (idx, cand) in candidates.iter().enumerate() {
                            let is_selected = current_jump_id == cand.id;
                            let cycle = would_create_cycle_for_connection(
                                &draft_for_pop,
                                &cand.id,
                                &all_conns,
                                &jump_map,
                            );
                            let port = if cand.port > 0 { cand.port } else { 22 };
                            let sub = if cycle {
                                tr("选择该节点将形成循环引用").to_owned()
                            } else {
                                format!("{}@{}:{port}", cand.username, cand.host)
                            };
                            let pop_pick = popover.clone();
                            let app_pick = app_weak.clone();
                            let jump_id = cand.id.clone();

                            rows = rows.child(
                                div()
                                    .id(SharedString::from(format!(
                                        "connection-editor-jump-opt-{idx}"
                                    )))
                                    .px(px(8.0))
                                    .py(px(6.0))
                                    .rounded(px(5.0))
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .when(is_selected, |el| el.bg(picker_theme.primary_soft))
                                    .when(cycle, |el| el.opacity(0.45))
                                    .when(!is_selected && !cycle, |el| {
                                        el.cursor_pointer()
                                            .hover(|s| s.bg(picker_theme.surface_hover))
                                    })
                                    .when(!cycle, |el| {
                                        el.on_click(move |_, window, cx| {
                                            cx.stop_propagation();
                                            let _ = pop_pick
                                                .update(cx, |pop, cx| pop.dismiss(window, cx));
                                            let _ = app_pick.update(cx, |app, cx| {
                                                app.handle_connection_action(
                                                    ConnectionAction::SetJumpHostId(
                                                        jump_id.clone(),
                                                    ),
                                                    window,
                                                    cx,
                                                );
                                            });
                                        })
                                    })
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .gap(px(1.0))
                                            .child(
                                                div()
                                                    .truncate()
                                                    .text_xs()
                                                    .font_weight(if is_selected {
                                                        FontWeight::SEMIBOLD
                                                    } else {
                                                        FontWeight::MEDIUM
                                                    })
                                                    .text_color(if is_selected {
                                                        picker_theme.accent_text()
                                                    } else {
                                                        picker_theme.text
                                                    })
                                                    .child(conn_short_label(cand)),
                                            )
                                            .child(
                                                div()
                                                    .truncate()
                                                    .text_size(px(10.5))
                                                    .text_color(if cycle {
                                                        picker_theme.error_text()
                                                    } else {
                                                        picker_theme.secondary_text()
                                                    })
                                                    .child(sub),
                                            ),
                                    )
                                    .when(is_selected, |el| {
                                        el.child(
                                            Icon::new(IconName::Check)
                                                .size(px(12.5))
                                                .text_color(picker_theme.accent_text()),
                                        )
                                    }),
                            );
                        }
                    }

                    let panel = div()
                        .id("connection-editor-jump-panel")
                        .occlude()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .w(px(300.0))
                        .rounded(px(8.0))
                        .bg(picker_theme.surface)
                        .border_1()
                        .border_color(picker_theme.line)
                        .child(rows);
                    enter_floating_popover(panel, "connection-editor-jump-panel-enter", cx)
                })
                .into_any_element()
        };

        let preview_box: AnyElement =
            match resolve_jump_chain(&draft_conn, all_connections, group_jump_hosts) {
                Err(err) => div()
                    .p(px(8.0))
                    .rounded(px(6.0))
                    .bg(theme.danger_soft)
                    .text_xs()
                    .text_color(theme.error_text())
                    .child(err.to_user_message())
                    .into_any_element(),
                Ok(chain) if !chain.hops.is_empty() => {
                    let hop_count = chain.hops.len();
                    let mut nodes: Vec<AnyElement> = Vec::new();
                    let chip = |label: String, highlight: bool| {
                        div()
                            .px(px(6.0))
                            .py(px(2.0))
                            .rounded(px(4.0))
                            .bg(if highlight {
                                theme.primary_soft
                            } else {
                                theme.surface
                            })
                            .border_1()
                            .border_color(if highlight { theme.primary } else { theme.line })
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if highlight {
                                theme.accent_text()
                            } else {
                                theme.text
                            })
                            .child(label)
                            .into_any_element()
                    };
                    nodes.push(chip(
                        if crate::i18n::english() {
                            "Local".into()
                        } else {
                            "本地".into()
                        },
                        false,
                    ));
                    for hop in &chain.hops {
                        nodes.push(
                            Icon::new(IconName::ArrowRight)
                                .size(px(11.0))
                                .text_color(theme.muted)
                                .into_any_element(),
                        );
                        nodes.push(chip(conn_short_label(hop), false));
                    }
                    nodes.push(
                        Icon::new(IconName::ArrowRight)
                            .size(px(11.0))
                            .text_color(theme.muted)
                            .into_any_element(),
                    );
                    nodes.push(chip(draft_target_label.clone(), true));

                    let hop_badge = if crate::i18n::english() {
                        if hop_count == 1 {
                            "1 hop".to_owned()
                        } else {
                            format!("{hop_count} hops")
                        }
                    } else {
                        format!("经 {hop_count} 级跳板")
                    };

                    div()
                        .p(px(8.0))
                        .rounded(px(6.0))
                        .bg(theme.canvas)
                        .border_1()
                        .border_color(theme.line)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .flex_wrap()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .flex_wrap()
                                .children(nodes),
                        )
                        .child(
                            div()
                                .px(px(6.0))
                                .py(px(1.0))
                                .rounded_full()
                                .bg(theme.surface_strong)
                                .text_size(px(10.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.muted_strong)
                                .child(hop_badge),
                        )
                        .into_any_element()
                }
                Ok(_) => div()
                    .p(px(8.0))
                    .rounded(px(6.0))
                    .bg(theme.canvas)
                    .border_1()
                    .border_color(theme.line)
                    .text_xs()
                    .text_color(theme.secondary_text())
                    .child(tr("尚未选择跳板机"))
                    .into_any_element(),
            };

        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(jump_picker)
            .child(preview_box)
            .into_any_element()
    } else {
        let caption = match editor.jump_mode {
            JumpHostMode::Direct => tr("当前为直连模式，直接连接目标主机。").to_owned(),
            JumpHostMode::Inherit => match group_jh_conn {
                Some(jh) if !editor.original.id.is_empty() && jh.id == editor.original.id => {
                    tr("当前连接即该分组默认跳板机，连接自身时自动直连。").to_owned()
                }
                Some(_) => match resolve_jump_chain(&draft_conn, all_connections, group_jump_hosts)
                {
                    Ok(chain) if !chain.hops.is_empty() => format!(
                        "{}「{draft_group}」：{}",
                        tr("跟随"),
                        format_chain_arrow_label(&chain.hops, &draft_target_label)
                    ),
                    Ok(_) => format!(
                        "「{}」{}",
                        group_label(&draft_group),
                        tr("分组暂未设置默认跳板机，当前将按直连建立会话。")
                    ),
                    Err(err) => err.to_user_message(),
                },
                None => format!(
                    "「{}」{}",
                    group_label(&draft_group),
                    tr("分组暂未设置默认跳板机，当前将按直连建立会话。")
                ),
            },
            JumpHostMode::Custom => unreachable!(),
        };
        div()
            .truncate()
            .text_xs()
            .text_color(theme.secondary_text())
            .child(caption)
            .into_any_element()
    };

    div()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .when(!bastion_deps.is_empty(), |el| {
            let summary = format_bastion_dependents_summary(&bastion_deps);
            let notice = if crate::i18n::english() {
                format!(
                    "Acting as jump host for {summary}. Host/credential edits affect those routes."
                )
            } else {
                format!("该连接正作为跳板机服务于 {summary}，修改主机或认证信息将同步生效。")
            };
            el.child(
                div()
                    .p(px(9.0))
                    .rounded(px(6.0))
                    .bg(theme.primary_soft)
                    .text_xs()
                    .text_color(theme.accent_text())
                    .flex()
                    .items_start()
                    .gap(px(7.0))
                    .child(
                        div()
                            .flex_shrink_0()
                            .mt(px(1.0))
                            .child(Icon::new(IconName::Info).size(px(14.0))),
                    )
                    .child(notice),
            )
        })
        .child(field(
            crate::i18n::tr("连接别名"),
            input(&editor.name),
            theme,
        ))
        .child(
            div()
                .flex()
                .gap(px(12.0))
                .child(
                    field(crate::i18n::tr("主机"), input(&editor.host), theme)
                        .flex_1()
                        .min_w_0(),
                )
                .child(field(crate::i18n::tr("端口"), input(&editor.port), theme).w(px(96.0))),
        )
        .child(
            div()
                .flex()
                .gap(px(12.0))
                .child(
                    field(crate::i18n::tr("用户名"), input(&editor.username), theme)
                        .flex_1()
                        .min_w_0(),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(5.0))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.muted_strong)
                                .child(crate::i18n::tr("分组")),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .child(input(&editor.group).aria_label(tr("分组"))),
                                )
                                .child(group_picker),
                        ),
                ),
        )
        .child(marks::editor_buttons(
            editor.original.marks,
            busy,
            theme,
            cx,
        ))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(5.0))
                .text_xs()
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.muted_strong)
                        .child(crate::i18n::tr("认证方式")),
                )
                .child(
                    div()
                        .flex()
                        .gap(px(6.0))
                        .child(auth(
                            false,
                            crate::i18n::tr("密码"),
                            IconName::Lock,
                            "auth-password",
                            cx,
                        ))
                        .child(auth(
                            true,
                            crate::i18n::tr("私钥"),
                            IconName::KeyRound,
                            "auth-key",
                            cx,
                        )),
                ),
        )
        .when(editor.use_key, |el| {
            el.child(
                div()
                    .flex()
                    .gap(px(12.0))
                    .child(
                        field(crate::i18n::tr("私钥路径"), input(&editor.key_path), theme)
                            .flex_1()
                            .min_w_0(),
                    )
                    .child(
                        field(
                            crate::i18n::tr("私钥口令（可选）"),
                            input(&editor.passphrase)
                                .content_type(InputContentType::Password)
                                .mask_toggle(),
                            theme,
                        )
                        .flex_1()
                        .min_w_0(),
                    ),
            )
        })
        .when(!editor.use_key, |el| {
            el.child(field(
                crate::i18n::tr("密码"),
                input(&editor.password)
                    .content_type(InputContentType::Password)
                    .mask_toggle(),
                theme,
            ))
        })
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .text_xs()
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.muted_strong)
                        .child(tr("跳板机（ProxyJump）")),
                )
                .when(draft_is_ftp, |el| {
                    el.child(
                        div()
                            .text_xs()
                            .text_color(theme.secondary_text())
                            .child(tr("FTP 协议不支持通过 SSH 跳板机转发。")),
                    )
                })
                .when(!draft_is_ftp, |el| {
                    el.child(
                        div()
                            .flex()
                            .gap(px(6.0))
                            .child(jump_mode_btn(
                                JumpHostMode::Direct,
                                tr("直连").to_owned(),
                                "jump-mode-direct",
                                cx,
                            ))
                            .child(jump_mode_btn(
                                JumpHostMode::Inherit,
                                inherit_label,
                                "jump-mode-inherit",
                                cx,
                            ))
                            .child(jump_mode_btn(
                                JumpHostMode::Custom,
                                tr("指定跳板机").to_owned(),
                                "jump-mode-custom",
                                cx,
                            )),
                    )
                    .child(custom_jump_section)
                }),
        )
        .when(!draft_is_ftp, |el| {
            el.child(login_command_field(&editor.login_command, busy, theme, cx))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap(px(6.))
                        .text_xs()
                        .text_color(theme.muted_strong)
                        .child(tr("SSH 自动重连"))
                        .child(
                            div().flex().gap(px(5.)).children(
                                [
                                    (None, "retry-inherit", "跟随全局"),
                                    (Some(true), "retry-on", "开启"),
                                    (Some(false), "retry-off", "关闭"),
                                ]
                                .map(|(value, id, label)| {
                                    dispatch_button(
                                        toggle_button(
                                            id,
                                            tr(label),
                                            editor.original.auto_reconnect == value,
                                            theme,
                                        ),
                                        ConnectionAction::SetReconnect(value),
                                        cx,
                                    )
                                    .disabled(busy)
                                }),
                            ),
                        ),
                )
        })
        .children(render_feedback(
            "connection-editor-feedback-enter",
            progress,
            editor.feedback.as_deref(),
            theme,
            cx,
        ))
}

fn login_command_field(
    picker: &LoginCommandPicker,
    busy: bool,
    theme: &KunTheme,
    cx: &mut Context<KunTerminalApp>,
) -> AnyElement {
    let label = tr("登录后自动运行快捷命令");
    let off = tr("不运行");
    let choice = picker.choice();
    let current = choice.map_or(off, |item| item.label.as_str());
    let trigger = compact_button("connection-login-command", current.to_owned())
        .outline()
        .w_full()
        .h(px(32.0))
        .dropdown_caret(true);
    let field = if busy || picker.choices.is_empty() {
        trigger.disabled(true).into_any_element()
    } else {
        let app = cx.weak_entity();
        let choices = picker.choices.clone();
        let selected = picker.selected.clone();
        trigger
            .dropdown_menu_with_anchor(Anchor::BottomLeft, move |menu, _, _| {
                let item = |id: &str, text: &str| {
                    let app = app.clone();
                    let id = id.to_owned();
                    PopupMenuItem::new(text.to_owned())
                        .checked(id == selected)
                        .on_click(move |_, window, cx| {
                            let _ = app.update(cx, |app, cx| {
                                app.handle_connection_action(
                                    ConnectionAction::SetLoginCommand(id.clone()),
                                    window,
                                    cx,
                                );
                            });
                        })
                };
                let mut menu = menu
                    .accessibility_label(label)
                    .min_w(px(300.0))
                    .max_w(px(480.0))
                    .max_h(px(210.0))
                    .scrollable(true)
                    .item(item("", off))
                    .separator();
                for command in choices.iter() {
                    menu = menu.item(item(&command.id, &command.label));
                }
                menu
            })
            .into_any_element()
    };
    let warning = picker.warning.or_else(|| {
        choice
            .filter(|item| item.sends_secret)
            .map(|_| "此命令会向服务器发送密码，请确认主机可信。")
    });
    div()
        .flex()
        .flex_col()
        .gap(px(5.0))
        .text_xs()
        .child(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.muted_strong)
                .child(label),
        )
        .child(field)
        .when_some(warning, |el, text| {
            el.child(div().text_color(theme.warning_text()).child(tr(text)))
        })
        .when(warning.is_none() && picker.choices.is_empty(), |el| {
            el.child(
                div()
                    .text_color(theme.secondary_text())
                    .child(tr("请先在终端的快捷命令面板中新建命令。")),
            )
        })
        .into_any_element()
}

fn field(label: &'static str, input: Input, theme: &KunTheme) -> gpui_kit::Div {
    div()
        .flex()
        .flex_col()
        .gap(px(5.0))
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.muted_strong)
                .child(label),
        )
        .child(input.aria_label(label))
}

fn editor_footer(
    _editor: &ConnectionEditor,
    progress: Option<&'static str>,
    cx: &mut Context<KunTerminalApp>,
) -> AnyElement {
    let busy = progress.is_some();
    div()
        .flex()
        .justify_end()
        .items_center()
        .gap(px(8.0))
        .flex_wrap()
        .child(
            dispatch_button(
                action_button("connection-test-draft", tr("测试连接")).icon(IconName::FlaskConical),
                ConnectionAction::TestDraft,
                cx,
            )
            .loading(busy),
        )
        .child(div().flex_1())
        .child(
            dispatch_button(
                action_button("connection-editor-cancel", tr("取消")),
                ConnectionAction::Cancel,
                cx,
            )
            .disabled(busy),
        )
        .child(
            dispatch_button(
                action_button("connection-save", tr("保存")).primary(),
                ConnectionAction::Save,
                cx,
            )
            .disabled(busy),
        )
        .into_any_element()
}

fn confirmation_footer(
    label: &'static str,
    danger: bool,
    cx: &mut Context<KunTerminalApp>,
) -> AnyElement {
    div()
        .flex()
        .justify_end()
        .items_center()
        .gap(px(8.0))
        .child(dispatch_button(
            action_button("connection-confirm-cancel", tr("取消")),
            ConnectionAction::Cancel,
            cx,
        ))
        .child(
            dispatch_button(
                action_button("connection-confirm", label),
                ConnectionAction::Confirm,
                cx,
            )
            .when(danger, |btn| btn.danger())
            .when(!danger, |btn| btn.primary()),
        )
        .into_any_element()
}

fn host_key_details(conflict: &HostKeyConflict, theme: &KunTheme) -> impl IntoElement {
    let changed = conflict.kind == HostKeyConflictKind::Mismatch;
    let host = if conflict.host.contains(':') {
        format!("[{}]:{}", conflict.host, conflict.port)
    } else {
        format!("{}:{}", conflict.host, conflict.port)
    };
    let icon_color = if changed {
        theme.error_text()
    } else {
        theme.warning_text()
    };
    let warning = if changed {
        tr("服务器提供的指纹与已保存的指纹不同。仅在通过可信渠道核实新指纹后继续。")
    } else {
        tr("这是此主机首次提供的指纹。请通过可信渠道核对后继续。")
    };
    div()
        .w_full()
        .min_w_0()
        .whitespace_normal()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(
            div()
                .flex()
                .items_start()
                .gap(px(8.0))
                .p(px(10.0))
                .rounded(px(6.0))
                .bg(if changed {
                    theme.danger_soft
                } else {
                    theme.warning_soft
                })
                .child(
                    div()
                        .flex_shrink_0()
                        .mt(px(2.0))
                        .text_color(icon_color)
                        .child(Icon::new(IconName::TriangleAlert).size(px(16.0))),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .line_height(px(20.0))
                        .child(warning),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(5.0))
                .p(px(10.0))
                .rounded(px(6.0))
                .bg(theme.canvas)
                .when_some(
                    conflict
                        .total_hops
                        .filter(|&t| t > 1)
                        .zip(conflict.hop_index),
                    |el, (total, idx)| {
                        let role = if idx + 1 < total {
                            if crate::i18n::english() {
                                format!("Jump host ({}/{total})", idx + 1)
                            } else {
                                format!("跳板节点 ({}/{total})", idx + 1)
                            }
                        } else if crate::i18n::english() {
                            format!("Target host ({total}/{total})")
                        } else {
                            format!("目标主机 ({total}/{total})")
                        };
                        let node_label = if conflict.node_name.is_empty() {
                            role
                        } else {
                            format!("{role} · {}", conflict.node_name)
                        };
                        el.child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.accent_text())
                                .child(node_label),
                        )
                    },
                )
                .child(div().font_weight(FontWeight::SEMIBOLD).child(host))
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_strong)
                        .child(conflict.key_type.clone()),
                )
                .child(div().text_xs().child(conflict.fingerprint.clone())),
        )
        .when(conflict.total_hops.is_some_and(|t| t > 1), |el| {
            el.child(
                div()
                    .text_xs()
                    .text_color(theme.secondary_text())
                    .child(tr("多跳建连时会逐级校验尚未信任的跳板机与目标主机指纹。")),
            )
        })
}

fn render_feedback(
    id: &'static str,
    progress: Option<&'static str>,
    feedback: Option<&Feedback>,
    theme: &KunTheme,
    cx: &App,
) -> Option<AnyElement> {
    let (color, text_color, message, icon) = if let Some(progress) = progress {
        let accent = theme.accent_text();
        (
            theme.primary_soft,
            accent,
            tr(progress).to_owned(),
            Spinner::new().small().color(accent).into_any_element(),
        )
    } else {
        let feedback = feedback?;
        let (color, icon_color, icon) = if feedback.success {
            (
                theme.primary_soft,
                theme.accent_text(),
                IconName::CircleCheck,
            )
        } else {
            (theme.danger_soft, theme.error_text(), IconName::CircleAlert)
        };
        (
            color,
            icon_color,
            feedback.message.text(),
            div()
                .text_color(icon_color)
                .child(Icon::new(icon).size(px(14.0)))
                .into_any_element(),
        )
    };
    Some(enter_feedback(
        div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(8.0))
            .px(px(16.0))
            .py(px(8.0))
            .bg(color)
            .text_color(text_color)
            .text_xs()
            .child(div().flex_shrink_0().child(icon))
            .child(message),
        id,
        cx,
    ))
}

fn dispatch_button(
    button: Button,
    action: ConnectionAction,
    cx: &Context<KunTerminalApp>,
) -> Button {
    button.on_click(cx.listener(move |app, _, window, cx| {
        app.handle_connection_action(action.clone(), window, cx);
    }))
}

#[cfg(test)]
mod locale_tests {
    use super::*;
    use gpui_kit::{Render, TestAppContext, test::TestWindowExt};

    #[test]
    fn login_choices_use_stable_ids_and_never_display_payloads() {
        use kun_proto::{CommandGroup, CommandStep, CustomCommand};

        let commands = CommandState {
            groups: vec![CommandGroup {
                id: "ops".into(),
                name: "Ops".into(),
            }],
            commands: vec![
                CustomCommand {
                    id: "plain".into(),
                    name: "pwd".into(),
                    command: "plain body".into(),
                    ..Default::default()
                },
                CustomCommand {
                    id: "interactive".into(),
                    title: "Switch user".into(),
                    scope: kun_proto::ResourceScope::Group,
                    server_group: "Ops".into(),
                    steps: vec![CommandStep {
                        send: "secret body".into(),
                        secret: true,
                        ..Default::default()
                    }],
                    ..Default::default()
                },
                CustomCommand {
                    id: "other-server".into(),
                    title: "Other private".into(),
                    scope: kun_proto::ResourceScope::Private,
                    connection_id: "srv-other".into(),
                    command: "other body".into(),
                    ..Default::default()
                },
                CustomCommand {
                    id: "untitled".into(),
                    command: "untitled body".into(),
                    ..Default::default()
                },
                CustomCommand {
                    title: "No stable ID".into(),
                    command: "ignored".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let mut picker = LoginCommandPicker::for_connection(
            &commands,
            "interactive".into(),
            Some("srv-1"),
            Some("Ops"),
        );
        assert_eq!(picker.choices.len(), 2);
        assert!(
            picker
                .choices
                .iter()
                .all(|item| !item.label.contains("body"))
        );
        assert!(
            picker
                .choice()
                .unwrap()
                .label
                .starts_with("Ops / Switch user")
        );
        assert!(picker.choice().unwrap().sends_secret);
        picker.target_changed();
        assert!(picker.selected.is_empty());
        assert!(picker.warning.is_some());
        picker.select("plain".into());
        assert_eq!(picker.choice().unwrap().label, "pwd");
        assert!(picker.warning.is_none());
        picker.select(String::new());
        assert!(picker.choice().is_none());
        assert!(picker.warning.is_none());
    }

    #[test]
    fn deleted_login_command_is_unbound_on_save_with_a_warning() {
        let picker = LoginCommandPicker::new(&CommandState::default(), "deleted".into());
        assert!(picker.selected.is_empty());
        assert!(picker.warning.is_some());
    }

    #[gpui_kit::test]
    fn host_key_warning_and_long_host_wrap_inside_the_dialog(cx: &mut TestAppContext) {
        struct Panel(f32);
        impl Render for Panel {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let conflict = HostKeyConflict {
                    kind: HostKeyConflictKind::Mismatch,
                    host: format!("{}.example.test", "a".repeat(60)),
                    port: 8320,
                    key_type: "ssh-ed25519".into(),
                    fingerprint: format!("SHA256:{}", "A".repeat(43)),
                    message: String::new(),
                    node_name: String::new(),
                    hop_index: None,
                    total_hops: None,
                };
                div()
                    .w(px(self.0))
                    .text_sm()
                    .child(host_key_details(&conflict, &KunTheme::light()))
            }
        }

        cx.update(gpui_kit::init);
        let (panel, cx) = cx.add_window_view(|_, _| Panel(502.0));
        let scale = cx.update(|window, _| window.scale_factor());
        for language in ["en", "zh"] {
            let mut heights = |width| {
                cx.update(|window, app| {
                    crate::i18n::set_language(language, app);
                    panel.update(app, |panel, _| panel.0 = width);
                    window.render_frame(app);
                    let theme = KunTheme::light();
                    let quads = window.painted_quads();
                    [theme.danger_soft, theme.canvas].map(|color| {
                        let bounds = quads
                            .iter()
                            .find(|quad| quad.background.as_solid() == Some(color))
                            .expect("host key warning and details backgrounds")
                            .bounds;
                        assert_eq!(bounds.size.width, px(width).scale(scale));
                        bounds.size.height
                    })
                })
            };
            let wide = heights(1024.0);
            let normal = heights(502.0);
            let narrow = heights(160.0);
            // A single line plus padding when both sentences fit.
            assert_eq!(wide[0], px(40.0).scale(scale));
            assert!(normal[0] >= wide[0]);
            assert!(narrow[0] > normal[0], "{language} warning should wrap");
            assert!(narrow[1] > normal[1], "host and fingerprint should wrap");
        }
    }

    #[test]
    fn filtering_uses_the_stored_group_instead_of_a_translated_label() {
        let mut profile = Connection::default();
        assert_eq!(group_name(&profile), "");
        assert_eq!(group_label(group_name(&profile)), tr("默认"));
        for name in ["默认", "Default", "连接", "Production"] {
            profile.group = name.to_owned();
            assert_eq!(group_name(&profile), name);
            assert_eq!(group_label(group_name(&profile)), name);
        }
    }

    #[test]
    fn builds_group_sidebar_items_with_explicit_empty_groups_and_shared_counts() {
        let bastion = Connection {
            id: "b1".into(),
            name: "Pub Bastion".into(),
            host: "47.1.2.3".into(),
            protocol: "ssh".into(),
            ..Default::default()
        };
        let conn_prod = Connection {
            id: "c1".into(),
            group: "Prod".into(),
            ..Default::default()
        };
        let conn_def = Connection {
            id: "c2".into(),
            group: String::new(),
            ..Default::default()
        };
        let mut group_jumps = BTreeMap::new();
        group_jumps.insert("Prod".to_string(), "b1".to_string());
        let shared_prod = PortForwardRule {
            id: "pf1".into(),
            scope: kun_proto::PortForwardScope::Shared,
            group: "Prod".into(),
            ..Default::default()
        };
        let private_def = PortForwardRule {
            id: "pf2".into(),
            scope: kun_proto::PortForwardScope::Private,
            connection_id: "c2".into(),
            ..Default::default()
        };
        let items = build_group_sidebar_items(
            &[bastion, conn_prod, conn_def],
            &["Staging".to_string(), "Prod".to_string()],
            &group_jumps,
            &[shared_prod, private_def],
            &["c1".to_string()],
        );
        assert_eq!(
            items,
            vec![
                GroupSidebarItem {
                    key: String::new(),
                    connection_count: 2,
                    connected_count: 0,
                    shared_forward_count: 0,
                    jump_host_name: None,
                },
                GroupSidebarItem {
                    key: "Staging".into(),
                    connection_count: 0,
                    connected_count: 0,
                    shared_forward_count: 0,
                    jump_host_name: None,
                },
                GroupSidebarItem {
                    key: "Prod".into(),
                    connection_count: 1,
                    connected_count: 1,
                    shared_forward_count: 1,
                    jump_host_name: Some("Pub Bastion".into()),
                },
            ]
        );
    }

    #[test]
    fn formats_group_sidebar_summary_counts() {
        if crate::i18n::english() {
            assert_eq!(format_group_connection_count(0), "0 connections");
            assert_eq!(format_group_connection_count(1), "1 connection");
            assert_eq!(format_group_connection_count(3), "3 connections");
            assert_eq!(format_group_forward_count(1), "1 forward");
            assert_eq!(format_group_forward_count(2), "2 forwards");
        } else {
            assert_eq!(format_group_connection_count(0), "0 个连接");
            assert_eq!(format_group_connection_count(2), "2 个连接");
            assert_eq!(format_group_forward_count(1), "1 条转发");
            assert_eq!(format_group_forward_count(4), "4 条转发");
        }
    }

    #[test]
    fn formats_shared_forward_port_badge_without_duplicating_name_port() {
        let same_in_name = PortForwardRule {
            name: "服务 :3000".into(),
            direction: PortForwardDirection::Local,
            local_port: 3000,
            remote_port: 3000,
            ..Default::default()
        };
        assert_eq!(format_shared_forward_port_badge(&same_in_name), None);

        let same_not_in_name = PortForwardRule {
            name: "Vite dev".into(),
            direction: PortForwardDirection::Local,
            local_port: 3000,
            remote_port: 3000,
            ..Default::default()
        };
        assert_eq!(
            format_shared_forward_port_badge(&same_not_in_name),
            Some(":3000".into())
        );

        let mapped_local = PortForwardRule {
            name: "Web :8080".into(),
            direction: PortForwardDirection::Local,
            local_port: 8080,
            remote_port: 3000,
            ..Default::default()
        };
        assert_eq!(
            format_shared_forward_port_badge(&mapped_local),
            Some("8080→3000".into())
        );

        let mapped_remote = PortForwardRule {
            name: "Callback".into(),
            direction: PortForwardDirection::Remote,
            local_port: 3000,
            remote_port: 9000,
            ..Default::default()
        };
        assert_eq!(
            format_shared_forward_port_badge(&mapped_remote),
            Some("9000→3000".into())
        );
    }

    #[test]
    fn matches_queries_and_picks_shared_forward_status_color() {
        let bastion = Connection {
            id: "b1".into(),
            name: "Edge Gateway".into(),
            host: "47.1.2.3".into(),
            protocol: "ssh".into(),
            ..Default::default()
        };
        let conn = Connection {
            id: "c1".into(),
            name: "Web Prod".into(),
            host: "10.20.30.40".into(),
            username: "deploy".into(),
            protocol: "ssh".into(),
            jump_mode: JumpHostMode::Custom,
            jump_host_id: "b1".into(),
            ..Default::default()
        };
        let all = [bastion, conn.clone()];
        let jumps = BTreeMap::new();
        assert!(matches_connection_query(&conn, "", &all, &jumps));
        assert!(matches_connection_query(&conn, "prod", &all, &jumps));
        assert!(matches_connection_query(&conn, "10.20", &all, &jumps));
        assert!(matches_connection_query(&conn, "dep", &all, &jumps));
        assert!(matches_connection_query(&conn, "gateway", &all, &jumps));
        assert!(!matches_connection_query(&conn, "staging", &all, &jumps));

        if crate::i18n::english() {
            assert_eq!(
                format_search_in_all_label(1),
                "Show 1 match in All connections"
            );
            assert_eq!(
                format_search_in_all_label(3),
                "Show 3 matches in All connections"
            );
        } else {
            assert_eq!(format_search_in_all_label(2), "在全部连接中查看（2）");
        }

        let theme = KunTheme::light();
        assert_eq!(
            shared_forward_status_color(PortForwardRuleSummary::default(), &theme),
            None
        );
        assert_eq!(
            shared_forward_status_color(
                PortForwardRuleSummary {
                    running: 1,
                    starting: 1,
                    error: 1,
                },
                &theme,
            ),
            Some(theme.accent_text())
        );
        assert_eq!(
            shared_forward_status_color(
                PortForwardRuleSummary {
                    running: 0,
                    starting: 1,
                    error: 1,
                },
                &theme,
            ),
            Some(theme.warning)
        );
        assert_eq!(
            shared_forward_status_color(
                PortForwardRuleSummary {
                    running: 0,
                    starting: 0,
                    error: 1,
                },
                &theme,
            ),
            Some(theme.danger)
        );
    }
}
