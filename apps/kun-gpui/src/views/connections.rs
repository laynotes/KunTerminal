use std::collections::BTreeSet;

use gpui_kit::assets::IconName;
use gpui_kit::base::FocusTrapElement;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::input::{Input, InputContentType, InputState};
use gpui_kit::component::menu::{ContextMenuExt, PopupMenuItem};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Disableable, Icon, Sizable};
use gpui_kit::{
    AnyElement, App, Context, Entity, Focusable, FontWeight, Role, SharedString, Window, div,
    prelude::*, px,
};
use kun_core::{HostKeyConflict, HostKeyConflictKind};
use kun_proto::Connection;

use super::controls::{
    Button, action_button, compact_button, enter_backdrop, enter_feedback, ghost_toggle_button,
    icon_button, toggle_button,
};
use crate::app::connections::{
    ConnectionAction, ConnectionConfirmation, ConnectionUi, SshOperation, group_name, is_ftp,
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
    connected_ids: &[String],
    connecting_ids: &[String],
    state: &ConnectionUi,
    theme: &KunTheme,
    cx: &mut Context<KunTerminalApp>,
) -> AnyElement {
    let busy = state.progress.is_some();
    let query = state.search.read(cx).value().trim().to_lowercase();
    let groups: BTreeSet<_> = connections.iter().map(group_name).collect();
    let filtered: Vec<_> = connections
        .iter()
        .filter(|conn| {
            state
                .group
                .as_deref()
                .is_none_or(|group| group == group_name(conn))
                && [
                    conn.name.as_str(),
                    conn.host.as_str(),
                    conn.username.as_str(),
                ]
                .iter()
                .any(|text| text.to_lowercase().contains(&query))
        })
        .collect();

    div()
        .size_full()
        .flex()
        .flex_col()
        .bg(theme.surface)
        .child(
            div()
                .px(px(16.0))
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
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap(px(4.0))
                        .children(
                            std::iter::once(None)
                                .chain(groups.into_iter().map(Some))
                                .enumerate()
                                .map(|(index, group)| {
                                    let selected = state.group.as_deref() == group;
                                    let group_name = group.map_or(tr("全部"), group_label).to_owned();
                                    dispatch_button(
                                        ghost_toggle_button(
                                            SharedString::from(format!("connection-group-{index}")),
                                            group_name,
                                            selected,
                                            theme,
                                        ),
                                        ConnectionAction::Filter(group.map(str::to_owned)),
                                        cx,
                                    )
                                }),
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
                            let empty = connections.is_empty();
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
                                .child(if empty {
                                    crate::i18n::tr("暂无保存的连接")
                                } else {
                                    crate::i18n::tr("没有符合筛选条件的连接")
                                })
                                .when(empty, |el| {
                                    el.child(dispatch_button(
                                        action_button("connection-open-local", tr("打开本地终端")),
                                        ConnectionAction::OpenLocal,
                                        cx,
                                    ))
                                })
                                .into_any_element()
                        } else {
                            div()
                                .id("connections-list")
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scroll()
                                .children(filtered.into_iter().map(|conn| {
                                    render_connection_row(
                                        conn,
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
        )
        .into_any_element()
}

fn render_connection_row(
    conn: &Connection,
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

    let app = cx.weak_entity();
    let id = conn.id.clone();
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
                        .child(
                            div()
                                .max_w(px(112.0))
                                .truncate()
                                .px(px(5.0))
                                .py(px(1.0))
                                .rounded(px(3.0))
                                .bg(theme.muted_soft)
                                .child(group_label(group_name(conn)).to_owned()),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .child(format!("{}@{}", conn.username, conn.host)),
                        ),
                ),
        )
        .child(div().w(px(92.0)).child(format!("{protocol} · {port}")))
        .child(div().w(px(98.0)).text_color(theme.muted_strong).child(auth))
        .child(
            div()
                .w(px(136.0))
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
        )
        .child(
            div()
                .w(px(actions_width()))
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
                        icon_button("duplicate", IconName::Copy, tr("复制连接配置"))
                            .opacity(0.0)
                            .group_hover("connection-row", |el| el.opacity(1.0))
                            .focus_visible(|el| el.opacity(1.0)),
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
        .context_menu(move |menu, _, _| {
            let app = app.clone();
            let id = id.clone();
            menu.item(
                PopupMenuItem::new(tr("复制连接配置"))
                    .icon(Icon::new(IconName::Copy))
                    .disabled(busy)
                    .on_click(move |_, window, cx| {
                        let _ = app.update(cx, |app, cx| {
                            app.handle_connection_action(
                                ConnectionAction::Duplicate(id.clone()),
                                window,
                                cx,
                            )
                        });
                    }),
            )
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
    theme: &KunTheme,
    cx: &mut Context<KunTerminalApp>,
) -> Option<AnyElement> {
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
            let editor = state.editor.as_ref()?;
            let title = if editor.original.id.is_empty() {
                crate::i18n::tr("新建 SSH 连接")
            } else {
                crate::i18n::tr("编辑连接")
            };
            (
                title,
                editor_fields(editor, state.progress, theme, cx).into_any_element(),
                editor_footer(editor, state.progress, cx),
            )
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
                    .w(px(540.0))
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

fn editor_fields(
    editor: &ConnectionEditor,
    progress: Option<&'static str>,
    theme: &KunTheme,
    cx: &mut Context<KunTerminalApp>,
) -> impl IntoElement {
    let busy = progress.is_some();
    let input = |state| Input::new(state).disabled(busy);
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
                    field(crate::i18n::tr("分组"), input(&editor.group), theme)
                        .flex_1()
                        .min_w_0(),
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
}
