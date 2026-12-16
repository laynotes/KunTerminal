use std::collections::{BTreeMap, BTreeSet};

use gpui_kit::assets::IconName;
use gpui_kit::base::{FocusTrapElement, Popover};
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::input::{Input, InputContentType, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Disableable, Icon, Selectable, Sizable};
use gpui_kit::{
    Anchor, AnyElement, App, ClickEvent, Context, Entity, Focusable, FontWeight, Hsla,
    MouseButton, Role, SharedString, Window, div, prelude::*, px,
};
use kun_core::forward::PortForwardRuleSummary;
use kun_core::{HostKeyConflict, HostKeyConflictKind};
use kun_proto::{Connection, PortForwardDirection, PortForwardRule};

use super::controls::{
    Button, action_button, compact_button, enter_backdrop, enter_feedback,
    enter_floating_popover, icon_button, micro_button, small_icon_button, toggle_button,
};
use crate::app::connections::{
    ConnectionAction, ConnectionConfirmation, ConnectionFilter, ConnectionUi, SshOperation,
    group_name, is_ftp,
};
use crate::app::{Feedback, KunTerminalApp};
use crate::i18n::tr;
use crate::theme::KunTheme;

fn actions_width() -> f32 {
    if crate::i18n::english() { 224.0 } else { 208.0 }
}

fn status_width() -> f32 {
    if crate::i18n::english() { 112.0 } else { 96.0 }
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

fn matches_connection_query(conn: &Connection, query: &str) -> bool {
    query.is_empty()
        || [conn.name.as_str(), conn.host.as_str(), conn.username.as_str()]
            .iter()
            .any(|text| text.to_lowercase().contains(query))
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
        Some(theme.success)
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
}

fn build_group_sidebar_items(
    connections: &[Connection],
    explicit_groups: &[String],
    port_forwards: &[PortForwardRule],
    connected_ids: &[String],
) -> Vec<GroupSidebarItem> {
    let mut named_groups = BTreeSet::new();
    let mut conn_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut connected_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut forward_counts: BTreeMap<String, usize> = BTreeMap::new();

    for group in explicit_groups {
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
        });
    }
    for key in named_groups {
        items.push(GroupSidebarItem {
            connection_count: conn_counts.get(&key).copied().unwrap_or(0),
            connected_count: connected_counts.get(&key).copied().unwrap_or(0),
            shared_forward_count: forward_counts.get(&key).copied().unwrap_or(0),
            key,
        });
    }
    items
}

pub(crate) struct GroupEditor {
    pub renaming: Option<String>,
    pub name: Entity<InputState>,
    pub error: Option<String>,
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
        cx.subscribe_in(&name, window, |app, _, event: &InputEvent, window, cx| {
            match event {
                InputEvent::Change => {
                    app.clear_group_editor_error();
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    app.handle_connection_action(ConnectionAction::SaveGroupDialog, window, cx);
                }
                _ => {}
            }
        })
        .detach();
        Self {
            renaming,
            name,
            error: None,
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        let focus = self.name.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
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
    pub feedback: Option<Feedback>,
}

impl ConnectionEditor {
    pub fn new(
        original: Connection,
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
        let mut input = |value: &str, placeholder: &'static str, masked| {
            let field = cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value(value.to_owned())
                    .masked(masked)
            });
            crate::i18n::placeholder(&field, placeholder, window, cx);
            field
        };
        Self {
            name: input(&original.name, "例如 生产服务器", false),
            host: input(&original.host, "域名或 IP 地址", false),
            port: input(&port.to_string(), "22", false),
            username: input(&original.username, "SSH 用户名", false),
            group: input(&original.group, "默认", false),
            password: input(
                "",
                if is_new {
                    "输入密码"
                } else {
                    "留空以保留已保存的密码"
                },
                true,
            ),
            key_path: input(private_key(&original), "~/.ssh/id_ed25519", false),
            passphrase: input(
                "",
                if is_new {
                    "没有口令时可留空"
                } else {
                    "留空以保留已保存的口令"
                },
                true,
            ),
            original,
            use_key,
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
        conn.protocol = if is_ftp(&self.original) || conn.port == 21 { "ftp" } else { "ssh" }.to_string();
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

pub(crate) fn render_connections_view(
    connections: &[Connection],
    explicit_groups: &[String],
    port_forwards: &[PortForwardRule],
    connected_ids: &[String],
    connecting_ids: &[String],
    state: &ConnectionUi,
    theme: &KunTheme,
    cx: &mut Context<KunTerminalApp>,
) -> AnyElement {
    let busy = state.progress.is_some();
    let query = state.search.read(cx).value().trim().to_lowercase();
    let sidebar_groups =
        build_group_sidebar_items(connections, explicit_groups, port_forwards, connected_ids);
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
    let filtered: Vec<_> = connections
        .iter()
        .filter(|conn| {
            let matches_filter = match &state.filter {
                ConnectionFilter::All => true,
                ConnectionFilter::Connected => connected_ids.contains(&conn.id),
                ConnectionFilter::Group(group) => group == group_name(conn),
            };
            matches_filter && matches_connection_query(conn, &query)
        })
        .collect();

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
                .child(sidebar_nav_item(
                    "connection-nav-all",
                    Icon::new(IconName::Server).size(px(14.0)),
                    tr("全部连接"),
                    total_count,
                    matches!(state.filter, ConnectionFilter::All),
                    theme,
                )
                .on_click(cx.listener(|app, _, window, cx| {
                    app.handle_connection_action(
                        ConnectionAction::Filter(ConnectionFilter::All),
                        window,
                        cx,
                    );
                })))
                .child(
                    sidebar_nav_item(
                        "connection-nav-connected",
                        div()
                            .size(px(14.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(div().size(px(7.0)).rounded_full().bg(if active_count > 0 {
                                theme.success
                            } else {
                                theme.muted
                            })),
                        tr("已连接"),
                        active_count,
                        matches!(state.filter, ConnectionFilter::Connected),
                        theme,
                    )
                    .on_click(cx.listener(|app, _, window, cx| {
                        app.handle_connection_action(
                            ConnectionAction::Filter(ConnectionFilter::Connected),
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
                .flex_1()
                .min_h_0()
                .overflow_y_scrollbar()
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
                    render_group_sidebar_item(index, item, selected, busy, theme, cx)
                })),
        );

    let header_title = match &state.filter {
        ConnectionFilter::All => tr("全部连接").to_owned(),
        ConnectionFilter::Connected => tr("已连接").to_owned(),
        ConnectionFilter::Group(group) => group_label(group).to_owned(),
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
                busy,
                theme,
                cx,
            ))
        }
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
                        .gap(px(8.0))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text)
                                .child(header_title),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .child(
                            div().w(px(230.0)).child(
                                Input::new(&state.search)
                                    .small()
                                    .h(px(28.0))
                                    .cleanable(true)
                                    .aria_label(crate::i18n::tr("搜索连接"))
                                    .prefix(Icon::new(IconName::Search).size(px(14.0))),
                            ),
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
        .children(render_feedback(
            "connection-feedback-enter",
            state.progress,
            state.feedback.as_ref(),
            theme,
            cx,
        ))
        .child(
            div()
                .id("connections-table")
                .flex_1()
                .min_h_0()
                .overflow_x_scroll()
                .child(
                    div()
                        .size_full()
                        .min_w(px(436.0 + status_width() + actions_width()))
                        .flex()
                        .flex_col()
                        .child(
                            table_line(theme)
                                .flex_shrink_0()
                                .py(px(10.0))
                                .bg(theme.canvas)
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.muted_strong)
                                .child(div().flex_1().child(crate::i18n::tr("别名 / 主机")))
                                .child(div().w(px(92.0)).child(crate::i18n::tr("协议端口")))
                                .child(div().w(px(98.0)).child(crate::i18n::tr("认证方式")))
                                .child(div().w(px(136.0)).child(crate::i18n::tr("最近连接")))
                                .child(div().w(px(status_width())).child(tr("状态")))
                                .child(
                                    div()
                                        .w(px(actions_width()))
                                        .text_right()
                                        .child(crate::i18n::tr("操作")),
                                ),
                        )
                        .child(if filtered.is_empty() {
                            let empty_all = connections.is_empty();
                            let empty_connected = matches!(state.filter, ConnectionFilter::Connected)
                                && query.is_empty();
                            let empty_group = matches!(state.filter, ConnectionFilter::Group(_))
                                && query.is_empty();
                            let empty_text = if empty_all {
                                tr("暂无保存的连接")
                            } else if empty_connected {
                                tr("当前没有活动连接")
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
                                    .filter(|conn| matches_connection_query(conn, &query))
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
                                    el.child(dispatch_button(
                                        action_button("connection-open-local", tr("打开本地终端")),
                                        ConnectionAction::OpenLocal,
                                        cx,
                                    ))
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
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scrollbar()
                                .children(filtered.into_iter().map(|conn| {
                                    render_connection_row(
                                        conn,
                                        show_group_badge,
                                        &available_groups,
                                        connected_ids.contains(&conn.id),
                                        connecting_ids.contains(&conn.id),
                                        busy,
                                        theme,
                                        cx,
                                    )
                                }))
                                .into_any_element()
                        }),
                ),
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

fn group_menu_item(
    id: impl Into<gpui_kit::ElementId>,
    icon: IconName,
    label: &'static str,
    danger: bool,
    disabled: bool,
    theme: &KunTheme,
) -> gpui_kit::Stateful<gpui_kit::Div> {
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
        .when(!disabled, |el| el.cursor_pointer().hover(move |s| s.bg(hover_bg)))
        .child(
            Icon::new(icon)
                .size(px(13.0))
                .flex_shrink_0()
                .text_color(icon_color),
        )
        .child(div().flex_1().min_w_0().truncate().child(label))
}

fn render_group_sidebar_item(
    index: usize,
    item: GroupSidebarItem,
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
    .text_color(if selected {
        theme.accent_text()
    } else {
        theme.secondary_text()
    });

    let body = div()
        .id(SharedString::from(format!("connection-group-{index}")))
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
                .gap(px(7.0))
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
                ),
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
                    el.child(
                        div()
                            .flex_shrink_0()
                            .text_color(theme.muted)
                            .child("·"),
                    )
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
        let trigger_theme = theme.clone();
        let menu_theme = theme.clone();
        let menu_app = app_weak.clone();

        div()
            .absolute()
            .top(px(5.0))
            .right(px(5.0))
            .occlude()
            .child(
                Popover::new(SharedString::from(format!(
                    "connection-group-menu-popover-{}",
                    item.key
                )))
                .anchor(Anchor::TopRight)
                .offset(px(4.0))
                .trigger_with(move |open, _, _| {
                    small_icon_button(
                        SharedString::from(format!("connection-group-menu-{trigger_key}")),
                        IconName::Ellipsis,
                        tr("分组操作"),
                    )
                    .w(px(22.0))
                    .h(px(22.0))
                    .disabled(busy)
                    .text_color(if selected || open {
                        trigger_theme.accent_text()
                    } else {
                        trigger_theme.secondary_text()
                    })
                    .tint(
                        if selected {
                            trigger_theme.surface
                        } else {
                            trigger_theme.surface_hover
                        },
                        if selected {
                            trigger_theme.accent_text()
                        } else {
                            trigger_theme.text
                        },
                    )
                    .selected(open)
                    .when(open, |btn| {
                        btn.bg(if selected {
                            trigger_theme.surface
                        } else {
                            trigger_theme.surface_hover
                        })
                        .text_color(if selected {
                            trigger_theme.accent_text()
                        } else {
                            trigger_theme.text
                        })
                    })
                    .when(!selected && !open, |btn| {
                        btn.opacity(0.5)
                            .group_hover("connection-group-row", |el| el.opacity(1.0))
                            .focus_visible(|el| el.opacity(1.0))
                    })
                    .into_any_element()
                })
                .content(move |_, _, cx| {
                    let popover = cx.weak_entity();
                    let pop_edit = popover.clone();
                    let pop_del = popover.clone();
                    let app_edit = menu_app.clone();
                    let app_del = menu_app.clone();
                    let rename_key = menu_key.clone();
                    let delete_key = menu_key.clone();

                    let menu_card = div()
                        .id(SharedString::from(format!(
                            "connection-group-menu-card-{menu_key}"
                        )))
                        .occlude()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .w(px(if crate::i18n::english() { 116.0 } else { 104.0 }))
                        .p(px(4.0))
                        .rounded(px(8.0))
                        .bg(menu_theme.surface)
                        .border_1()
                        .border_color(menu_theme.line)
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            group_menu_item(
                                SharedString::from(format!(
                                    "connection-group-menu-edit-{menu_key}"
                                )),
                                IconName::Pencil,
                                tr("编辑"),
                                false,
                                busy,
                                &menu_theme,
                            )
                            .when(!busy, |el| {
                                el.on_click(move |_, window, cx| {
                                    cx.stop_propagation();
                                    let _ = pop_edit.update(cx, |pop, cx| pop.dismiss(window, cx));
                                    let _ = app_edit.update(cx, |app, cx| {
                                        app.handle_connection_action(
                                            ConnectionAction::OpenRenameGroup(rename_key.clone()),
                                            window,
                                            cx,
                                        );
                                    });
                                })
                            }),
                        )
                        .child(
                            group_menu_item(
                                SharedString::from(format!(
                                    "connection-group-menu-delete-{menu_key}"
                                )),
                                IconName::Trash,
                                tr("删除"),
                                true,
                                busy,
                                &menu_theme,
                            )
                            .when(!busy, |el| {
                                el.on_click(move |_, window, cx| {
                                    cx.stop_propagation();
                                    let _ = pop_del.update(cx, |pop, cx| pop.dismiss(window, cx));
                                    let _ = app_del.update(cx, |app, cx| {
                                        app.handle_connection_action(
                                            ConnectionAction::DeleteGroup(delete_key.clone()),
                                            window,
                                            cx,
                                        );
                                    });
                                })
                            }),
                        );

                    enter_floating_popover(
                        menu_card,
                        SharedString::from(format!("connection-group-menu-enter-{menu_key}")),
                        cx,
                    )
                }),
            )
    });

    let ctx_app = app_weak;
    let ctx_key = item.key;

    div()
        .group("connection-group-row")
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
        .context_menu(move |menu, _, _| {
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
                menu = menu
                    .separator()
                    .item(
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
                    )
                    .item(
                        PopupMenuItem::new(tr("删除"))
                            .icon(Icon::new(IconName::Trash))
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

fn render_group_shared_forwards_strip(
    group_key: &str,
    shared_rules: &[&PortForwardRule],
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
                                                ConnectionAction::DeleteSharedForward(del_r.clone()),
                                                window,
                                                cx,
                                            );
                                        });
                                    }),
                            )
                        })
                })),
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

fn render_connection_row(
    conn: &Connection,
    show_group_badge: bool,
    available_groups: &[String],
    connected: bool,
    connecting: bool,
    busy: bool,
    theme: &KunTheme,
    cx: &Context<KunTerminalApp>,
) -> AnyElement {
    let busy = busy || connecting;
    let ftp = is_ftp(conn);
    let protocol = if ftp { "FTP" } else { "SSH" };
    let port = if conn.port > 0 {
        conn.port
    } else if ftp {
        21
    } else {
        22
    };
    let status_color = if connected {
        theme.success
    } else {
        theme.muted
    };
    let auth = if conn.auth_type.trim().eq_ignore_ascii_case("key") {
        crate::i18n::tr("私钥")
    } else {
        crate::i18n::tr("密码")
    };

    let app_menu = cx.weak_entity();
    let id = conn.id.clone();
    let open_id = conn.id.clone();
    let id_menu = conn.id.clone();
    let current_group = group_name(conn).to_owned();
    let target_groups = available_groups.to_vec();
    let connect = if connected {
        dispatch_button(
            compact_button("disconnect", tr("断开")).danger(),
            ConnectionAction::Disconnect(id.clone()),
            cx,
        )
    } else {
        dispatch_button(
            compact_button("connect", tr("连接")).primary(),
            ConnectionAction::Run(id.clone(), SshOperation::Connect),
            cx,
        )
    };
    table_line(theme)
        .id(SharedString::from(format!("connection-{}", conn.id)))
        .group("connection-row")
        .py(px(10.0))
        .hover(|el| el.bg(theme.surface_hover))
        .child(
            div()
                .id(SharedString::from(format!("connection-open-{}", conn.id)))
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .when(!busy, |el| {
                    el.cursor_pointer().on_click(cx.listener(
                        move |app, event: &ClickEvent, window, cx| {
                            if event.click_count() == 2 {
                                app.handle_connection_action(
                                    ConnectionAction::OpenOrConnect(open_id.clone()),
                                    window,
                                    cx,
                                );
                            }
                        },
                    ))
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(3.0))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .truncate()
                                .child(conn.name.clone()),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .text_xs()
                                .text_color(theme.secondary_text())
                                .when(show_group_badge, |el| {
                                    el.child(
                                        div()
                                            .max_w(px(112.0))
                                            .truncate()
                                            .px(px(5.0))
                                            .py(px(1.0))
                                            .rounded(px(3.0))
                                            .bg(theme.muted_soft)
                                            .child(group_label(group_name(conn)).to_owned()),
                                    )
                                })
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .child(format!("{}@{}", conn.username, conn.host)),
                                ),
                        ),
                )
                .child(
                    div()
                        .w(px(92.0))
                        .flex_shrink_0()
                        .child(format!("{protocol} · {port}")),
                )
                .child(
                    div()
                        .w(px(98.0))
                        .flex_shrink_0()
                        .text_color(theme.muted_strong)
                        .child(auth),
                )
                .child(
                    div()
                        .w(px(136.0))
                        .flex_shrink_0()
                        .truncate()
                        .text_color(theme.secondary_text())
                        .child(
                            if conn.last_connected.is_empty() || conn.last_connected == "-" {
                                "—".to_owned()
                            } else {
                                conn.last_connected.clone()
                            },
                        ),
                )
                .child(
                    div()
                        .w(px(status_width()))
                        .flex_shrink_0()
                        .flex()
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
                        }),
                ),
        )
        .child(
            div()
                .w(px(actions_width()))
                .flex_shrink_0()
                .flex()
                .justify_end()
                .items_center()
                .gap(px(4.0))
                .child(connect.min_w(px(64.0)).disabled(busy))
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
            let mut menu = menu
                .item(
                    PopupMenuItem::new(tr("编辑连接"))
                        .icon(Icon::new(IconName::Pencil))
                        .disabled(busy)
                        .on_click({
                            let app = app_menu.clone();
                            let id = id_menu.clone();
                            move |_, window, cx| {
                                let _ = app.update(cx, |app, cx| {
                                    app.handle_connection_action(
                                        ConnectionAction::Edit(id.clone()),
                                        window,
                                        cx,
                                    );
                                });
                            }
                        }),
                )
                .item(
                    PopupMenuItem::new(tr("复制连接配置"))
                        .icon(Icon::new(IconName::Copy))
                        .disabled(busy)
                        .on_click({
                            let app = app_menu.clone();
                            let id = id_menu.clone();
                            move |_, window, cx| {
                                let _ = app.update(cx, |app, cx| {
                                    app.handle_connection_action(
                                        ConnectionAction::Duplicate(id.clone()),
                                        window,
                                        cx,
                                    );
                                });
                            }
                        }),
                );
            if !target_groups.is_empty() || !current_group.is_empty() {
                let sub_app = app_menu.clone();
                let sub_id = id_menu.clone();
                let sub_current = current_group.clone();
                let sub_groups = target_groups.clone();
                menu = menu.separator().submenu_with_icon(
                    Some(Icon::new(IconName::Layers)),
                    tr("移动到分组"),
                    window,
                    cx,
                    move |sub, _, _| {
                        let mut sub = sub.item(
                            PopupMenuItem::new(tr("默认"))
                                .checked(sub_current.is_empty())
                                .disabled(busy || sub_current.is_empty())
                                .on_click({
                                    let app = sub_app.clone();
                                    let id = sub_id.clone();
                                    move |_, window, cx| {
                                        let _ = app.update(cx, |app, cx| {
                                            app.handle_connection_action(
                                                ConnectionAction::MoveToGroup(
                                                    id.clone(),
                                                    String::new(),
                                                ),
                                                window,
                                                cx,
                                            );
                                        });
                                    }
                                }),
                        );
                        if !sub_groups.is_empty() {
                            sub = sub.separator();
                            for group in &sub_groups {
                                let is_current = sub_current == *group;
                                let target = group.clone();
                                let app = sub_app.clone();
                                let id = sub_id.clone();
                                sub = sub.item(
                                    PopupMenuItem::new(group.clone())
                                        .checked(is_current)
                                        .disabled(busy || is_current)
                                        .on_click(move |_, window, cx| {
                                            let _ = app.update(cx, |app, cx| {
                                                app.handle_connection_action(
                                                    ConnectionAction::MoveToGroup(
                                                        id.clone(),
                                                        target.clone(),
                                                    ),
                                                    window,
                                                    cx,
                                                );
                                            });
                                        }),
                                );
                            }
                        }
                        sub
                    },
                );
            }
            menu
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
    theme: &KunTheme,
    cx: &mut Context<KunTerminalApp>,
) -> Option<AnyElement> {
    let dialog_width = if state.confirmation.is_none() && state.group_editor.is_some() {
        px(420.0)
    } else {
        px(540.0)
    };
    let (title, body, footer) = match &state.confirmation {
        Some(ConnectionConfirmation::Delete { connection, active }) => {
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
            if let Some(group_editor) = &state.group_editor {
                let title = if group_editor.renaming.is_some() {
                    tr("重命名分组")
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
                    editor_fields(editor, existing_groups, state.progress, theme, cx)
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

fn group_editor_body(
    editor: &GroupEditor,
    theme: &KunTheme,
    cx: &App,
) -> impl IntoElement {
    let error_fb = editor.error.as_ref().map(|err| Feedback {
        success: false,
        message: err.clone().into(),
    });
    div()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(field(tr("分组名称"), Input::new(&editor.name), theme))
        .when(editor.renaming.is_some(), |el| {
            el.child(
                div()
                    .text_xs()
                    .text_color(theme.secondary_text())
                    .child(tr(
                        "重命名后，分组内所有连接和绑定的共享端口转发规则将自动同步更新。",
                    )),
            )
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
    progress: Option<&'static str>,
    theme: &KunTheme,
    cx: &mut Context<KunTerminalApp>,
) -> impl IntoElement {
    let busy = progress.is_some();
    let input = |state| Input::new(state).disabled(busy);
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

    div()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(field(crate::i18n::tr("连接别名"), input(&editor.name), theme))
        .child(
            div()
                .flex()
                .gap(px(12.0))
                .child(field(crate::i18n::tr("主机"), input(&editor.host), theme).flex_1().min_w_0())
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
                        .child(auth(false, crate::i18n::tr("密码"), IconName::Lock, "auth-password", cx))
                        .child(auth(true, crate::i18n::tr("私钥"), IconName::KeyRound, "auth-key", cx)),
                ),
        )
        .when(editor.use_key, |el| {
            el.child(field(crate::i18n::tr("私钥路径"), input(&editor.key_path), theme))
                .child(field(
                    crate::i18n::tr("私钥口令（可选）"),
                    input(&editor.passphrase)
                        .content_type(InputContentType::Password)
                        .mask_toggle(),
                    theme,
                ))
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
        .children(render_feedback(
            "connection-editor-feedback-enter",
            progress,
            editor.feedback.as_ref(),
            theme,
            cx,
        ))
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
    div()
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
                        .text_color(icon_color)
                        .child(Icon::new(IconName::TriangleAlert).size(px(16.0))),
                )
                .child(if changed {
                    crate::i18n::tr("服务器提供的指纹与已保存的指纹不同。仅在通过可信渠道核实新指纹后继续。")
                } else {
                    crate::i18n::tr("这是此主机首次提供的指纹。请通过可信渠道核对后继续。")
                }),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(5.0))
                .p(px(10.0))
                .rounded(px(6.0))
                .bg(theme.canvas)
                .child(div().font_weight(FontWeight::SEMIBOLD).child(host))
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_strong)
                        .child(conflict.key_type.clone()),
                )
                .child(div().text_xs().child(conflict.fingerprint.clone())),
        )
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
            (
                theme.danger_soft,
                theme.error_text(),
                IconName::CircleAlert,
            )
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
    Some(
        enter_feedback(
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
        ),
    )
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
            &[conn_prod, conn_def],
            &["Staging".to_string(), "Prod".to_string()],
            &[shared_prod, private_def],
            &["c1".to_string()],
        );
        assert_eq!(
            items,
            vec![
                GroupSidebarItem {
                    key: String::new(),
                    connection_count: 1,
                    connected_count: 0,
                    shared_forward_count: 0,
                },
                GroupSidebarItem {
                    key: "Prod".into(),
                    connection_count: 1,
                    connected_count: 1,
                    shared_forward_count: 1,
                },
                GroupSidebarItem {
                    key: "Staging".into(),
                    connection_count: 0,
                    connected_count: 0,
                    shared_forward_count: 0,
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
        let conn = Connection {
            name: "Web Prod".into(),
            host: "10.20.30.40".into(),
            username: "deploy".into(),
            ..Default::default()
        };
        assert!(matches_connection_query(&conn, ""));
        assert!(matches_connection_query(&conn, "prod"));
        assert!(matches_connection_query(&conn, "10.20"));
        assert!(matches_connection_query(&conn, "dep"));
        assert!(!matches_connection_query(&conn, "staging"));

        if crate::i18n::english() {
            assert_eq!(format_search_in_all_label(1), "Show 1 match in All connections");
            assert_eq!(format_search_in_all_label(3), "Show 3 matches in All connections");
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
            Some(theme.success)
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
