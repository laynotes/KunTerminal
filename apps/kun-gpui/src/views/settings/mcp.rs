use super::*;
use crate::app::mcp::{McpSettingsTab, State, policy_hint, preview, t};
use crate::views::controls::{error_notification, notice_notification};
use gpui_kit::{ClipboardItem, component::WindowExt};
use kun_proto::McpPolicy;

#[derive(Clone, Copy)]
enum Format {
    Json,
    Codex,
}

fn client_config(format: Format) -> Option<String> {
    let executable = std::env::current_exe().ok()?;
    let executable = executable.to_str()?;
    #[cfg(windows)]
    let executable = executable.strip_prefix(r"\\?\").unwrap_or(executable);
    match format {
        Format::Json => {
            let config = serde_json::json!({
                "mcpServers": {
                    "kunterminal": { "command":executable, "args":["--mcp-stdio"] }
                }
            });
            serde_json::to_string_pretty(&config).ok()
        }
        Format::Codex => {
            // JSON quoting escapes backslashes and quotes in TOML basic strings.
            let path = serde_json::to_string(executable).ok()?;
            Some(format!(
                "[mcp_servers.kunterminal]\ncommand = {path}\nargs = [\"--mcp-stdio\"]\ntool_timeout_sec = 300\n"
            ))
        }
    }
}

fn copy_button(format: Format) -> impl IntoElement {
    let (id, label) = match format {
        Format::Json => ("mcp-copy", t("复制 JSON", "Copy JSON")),
        Format::Codex => ("mcp-copy-codex", t("复制 Codex 配置", "Copy for Codex")),
    };
    compact_button(id, label)
        .icon(IconName::Copy)
        .on_click(move |_, window, cx| {
            let Some(text) = client_config(format) else {
                let message = t("无法获取程序路径", "Cannot read application path");
                window.push_notification(error_notification(message, cx), cx);
                return;
            };
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            let message = t("已复制 MCP 配置", "MCP configuration copied");
            window.push_notification(notice_notification(message, cx), cx);
        })
}

fn status(state: &State, theme: &KunTheme) -> impl IntoElement {
    let (message, color) = if !state.enabled {
        (t("已关闭", "Off").to_owned(), theme.secondary_text())
    } else if state.service.is_none() {
        (
            t(
                "启动失败，请检查配置目录权限后重新开启。",
                "Startup failed. Check directory permissions and re-enable.",
            )
            .to_owned(),
            theme.error_text(),
        )
    } else if state.clients == 0 {
        (
            t(
                "运行中 · 等待本机客户端连接",
                "Running · Waiting for a local client",
            )
            .to_owned(),
            theme.accent_text(),
        )
    } else {
        let message = if crate::i18n::english() {
            format!("Running · Connected clients ({})", state.clients)
        } else {
            format!("运行中 · 已连接 {} 个客户端", state.clients)
        };
        (message, theme.accent_text())
    };
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .text_xs()
        .text_color(color)
        .child(div().size(px(6.)).rounded_full().bg(color))
        .child(message)
}

fn tool_label(tool: &str) -> &'static str {
    match tool {
        "list_servers" => t("列出服务器", "List servers"),
        "check_server" => t("健康检查", "Health check"),
        "run_action" => t("快捷命令", "Quick command"),
        "exec_command" => t("临时命令", "One-off command"),
        "upload_file" => t("上传文件", "Upload"),
        "read_file" => t("读取文件", "Read file"),
        "write_file" => t("写入文件", "Write file"),
        "list_files" => t("列出目录", "List files"),
        "download_file" => t("下载文件", "Download"),
        "open_session" => t("打开会话", "Open session"),
        "close_session" => t("关闭会话", "Close session"),
        "open_terminal" => t("打开终端", "Open terminal"),
        "send_terminal_input" => t("终端输入", "Terminal input"),
        "read_terminal_output" => t("读取终端输出", "Read terminal output"),
        "close_terminal" => t("关闭终端", "Close terminal"),
        _ => t("其他", "Other"),
    }
}

fn status_label(status: &str) -> String {
    match status {
        "OK" => t("成功", "OK"),
        "ACTION_FAILED" => t("命令失败", "Command failed"),
        "DENIED" => t("已拒绝", "Denied"),
        "APPROVAL_EXPIRED" => t("确认超时", "Approval expired"),
        "APPROVAL_UNAVAILABLE" => t("无法确认", "No prompt available"),
        "CANCELLED" => t("已取消", "Cancelled"),
        "ACTION_RESULT_UNKNOWN" | "UPLOAD_RESULT_UNKNOWN" => t("结果未知", "Result unknown"),
        "RATE_LIMITED" => t("频率限制", "Rate limited"),
        "BUSY" => t("正忙", "Busy"),
        "INVALID_COMMAND"
        | "INVALID_ARGUMENTS"
        | "INVALID_SERVICE"
        | "INVALID_MOUNT"
        | "INVALID_CHECK"
        | "INVALID_LOCAL_PATH"
        | "INVALID_REMOTE_PATH" => t("参数无效", "Invalid input"),
        "SENSITIVE_REMOTE_PATH" => t("敏感路径已拒绝", "Sensitive path rejected"),
        "NOT_FOUND" => t("文件不存在", "Not found"),
        "NOT_TEXT" => t("非文本文件", "Not a text file"),
        "FILE_TOO_LARGE" => t("文件过大", "File too large"),
        "DESTINATION_EXISTS" => t("目标已存在", "Destination exists"),
        "LOCAL_WRITE_FAILED" => t("本机写入失败", "Local write failed"),
        "SESSION_LIMIT" => t(
            "会话已达上限，请关闭空闲会话或终端",
            "Session limit reached. Close an idle session or terminal.",
        ),
        "SESSION_NOT_FOUND" | "TERMINAL_NOT_FOUND" | "TERMINAL_CLOSED" => {
            t("会话或终端不可用", "Session or terminal unavailable")
        }
        "NOT_AVAILABLE" | "MCP_DISABLED" => t("不可用", "Unavailable"),
        "AUTHORIZATION_CHANGED" => t("授权已变更", "Access changed"),
        "APP_UNAVAILABLE" => t("应用不可用", "App unavailable"),
        "TOO_MANY_RESULTS" => t("结果过多", "Too many results"),
        "ROUTE_UNAVAILABLE" => t("路由不可用", "Route unavailable"),
        "HOST_KEY_REQUIRED" => t("需要确认主机密钥", "Host key not trusted"),
        "CONFIG_UNAVAILABLE" | "INTERNAL_ERROR" => t("内部错误", "Internal error"),
        "TIMEOUT" => t("超时", "Timed out"),
        "SWITCH_USER_FAILED" => t("切换用户失败", "Switch user failed"),
        "SSH_FAILED"
        | "SFTP_FAILED"
        | "AUTH_FAILED"
        | "CHECK_FAILED"
        | "INVALID_CHECK_RESULT"
        | "EXEC_REFUSED" => t("连接或执行失败", "Connection or execution failed"),
        other => other,
    }
    .to_owned()
}

fn duration(ms: u64) -> String {
    if ms < 1000 {
        format!("{ms} ms")
    } else {
        format!("{:.1} s", ms as f64 / 1000.0)
    }
}

fn policy_selector(
    theme: &KunTheme,
    app: WeakEntity<KunTerminalApp>,
    selected: McpPolicy,
) -> impl IntoElement {
    div().flex().flex_wrap().gap(px(6.)).children(
        [
            (McpPolicy::Strict, "mcp-policy-strict", t("严格", "Strict")),
            (
                McpPolicy::Standard,
                "mcp-policy-standard",
                t("标准（默认）", "Standard (default)"),
            ),
            (McpPolicy::Open, "mcp-policy-open", t("放开", "Open")),
        ]
        .into_iter()
        .map(|(policy, id, title)| {
            let app = app.clone();
            toggle_button(id, title, selected == policy, theme)
                .tooltip(policy_hint(policy))
                .on_click(move |_, window, cx| {
                    let _ = app.update(cx, |app, cx| app.set_mcp_policy(policy, window, cx));
                })
        }),
    )
}

fn mcp_tab_button(
    id: &'static str,
    label: String,
    selected: bool,
    theme: &KunTheme,
    on_click: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover_text = theme.text;
    gpui_kit::base::Button::new(id)
        .role(gpui_kit::Role::Tab)
        .selected(selected)
        .accessibility_label(label.clone())
        .h_full()
        .px(px(2.0))
        .flex()
        .items_center()
        .justify_center()
        .border_b_2()
        .border_color(if selected {
            theme.primary
        } else {
            gpui_kit::transparent_black()
        })
        .text_xs()
        .font_weight(if selected {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::MEDIUM
        })
        .text_color(if selected {
            theme.accent_text()
        } else {
            theme.secondary_text()
        })
        .cursor_pointer()
        .hover(move |style| style.text_color(hover_text))
        .child(label)
        .on_click(on_click)
}

pub(super) fn render(
    theme: &KunTheme,
    active_tab: McpSettingsTab,
    app: WeakEntity<KunTerminalApp>,
    cx: &App,
) -> AnyElement {
    let state = cx.global::<State>();
    let hint = |text: &'static str| {
        div()
            .text_xs()
            .text_color(theme.secondary_text())
            .child(text)
    };
    let stack = || div().flex().flex_col().gap(px(10.)).min_w_0();
    let config_tab_app = app.clone();
    let activity_tab_app = app.clone();
    let activity_label = if state.recent.is_empty() {
        t("调用日志", "Activity").to_owned()
    } else if crate::i18n::english() {
        format!("Activity ({})", state.recent.len())
    } else {
        format!("调用日志 ({})", state.recent.len())
    };
    let tab_bar = div()
        .id("mcp-tabs")
        .role(gpui_kit::Role::TabList)
        .w_full()
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap(px(16.0))
        .h(px(36.0))
        .border_b_1()
        .border_color(theme.line_soft)
        .child(mcp_tab_button(
            "mcp-tab-config",
            t("服务与访问", "Settings").to_owned(),
            active_tab == McpSettingsTab::Config,
            theme,
            move |_, _, cx| {
                let _ = config_tab_app.update(cx, |app, cx| {
                    app.set_mcp_settings_tab(McpSettingsTab::Config, cx)
                });
            },
        ))
        .child(mcp_tab_button(
            "mcp-tab-activity",
            activity_label,
            active_tab == McpSettingsTab::Activity,
            theme,
            move |_, _, cx| {
                let _ = activity_tab_app.update(cx, |app, cx| {
                    app.set_mcp_settings_tab(McpSettingsTab::Activity, cx)
                });
            },
        ));

    if active_tab == McpSettingsTab::Activity {
        let clear_app = app;
        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .flex_wrap()
            .gap(px(8.))
            .child(hint(t(
                "仅保留本次应用运行期间最近 50 次调用（时间、工具、服务器、状态、耗时与摘要），不记录输出正文，退出后清除。",
                "The last 50 calls are kept in memory for this run: time, tool, server, status, duration, and summary. Output text is not stored. History clears when the app exits.",
            )))
            .when(!state.recent.is_empty(), |el| {
                el.child(
                    compact_button("mcp-clear-activity", t("清空", "Clear"))
                        .icon(IconName::Trash)
                        .on_click(move |_, _, cx| {
                            let _ = clear_app.update(cx, |app, cx| app.clear_mcp_recent(cx));
                        }),
                )
            });
        let activity = stack()
            .child(header)
            .when(state.recent.is_empty(), |el| {
                el.child(
                    div()
                        .py(px(28.))
                        .text_center()
                        .text_xs()
                        .text_color(theme.secondary_text())
                        .child(t("暂无调用", "No calls yet")),
                )
            })
            .children(state.recent.iter().map(|(time, record)| {
                let ok = record.status == "OK";
                let color = if ok {
                    theme.accent_text()
                } else {
                    theme.error_text()
                };
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .border_t_1()
                    .border_color(theme.line_soft)
                    .pt(px(8.))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(8.))
                            .items_center()
                            .text_xs()
                            .child(div().text_color(theme.secondary_text()).child(time.clone()))
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(tool_label(record.tool)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .child(record.server.clone().unwrap_or_else(|| "—".into())),
                            )
                            .child(div().text_color(color).child(status_label(record.status)))
                            .child(
                                div()
                                    .text_color(theme.secondary_text())
                                    .child(duration(record.duration_ms)),
                            ),
                    )
                    .children(record.detail.as_ref().map(|detail| {
                        div()
                            .w_full()
                            .min_w_0()
                            .text_xs()
                            .text_color(theme.secondary_text())
                            .whitespace_normal()
                            .child(preview(detail, false))
                    }))
            }));
        return stack()
            .w_full()
            .gap(px(12.))
            .child(tab_bar)
            .child(setting_card(
                theme,
                t("调用操作日志", "Activity log"),
                activity.into_any_element(),
            ))
            .into_any_element();
    }

    let toggle_app = app.clone();
    let grant_app = app.clone();
    let revoke_app = app.clone();
    let cmd_scope_app = app.clone();
    let label = t("允许本机 AI 客户端接入", "Allow local AI clients");
    let toggle = Switch::new("mcp-enabled")
        .small()
        .accessibility_label(label)
        .checked(state.enabled)
        .on_change(move |enabled, window, cx| {
            let _ = toggle_app.update(cx, |app, cx| app.set_mcp(*enabled, window, cx));
        });
    let service = stack()
        .child(setting_row(theme, label, toggle))
        .child(status(state, theme))
        .child(hint(t(
            "KunTerminal 运行时，同一系统用户下的本机客户端可查看已授权服务器的别名、主机地址（IP 或域名）和端口，并查询运行状态。",
            "While KunTerminal runs, local clients under your OS account can see each shared server’s alias, host address (IP or domain), and port, and check its health.",
        )));
    let scope = t("全部允许 SSH 连接", "Allow all SSH connections");
    let scope_app = app.clone();
    let all_ssh = Switch::new("mcp-allow-all-ssh")
        .small()
        .accessibility_label(scope)
        .checked(state.allow_all_ssh)
        .on_change(move |enabled, window, cx| {
            let _ = scope_app.update(cx, |app, cx| {
                app.set_mcp_allow_all_ssh(*enabled, window, cx)
            });
        });
    let cmd_scope = t(
        "全部允许快捷命令（含切换用户）",
        "Allow all quick commands (including switch-user)",
    );
    let all_cmds = Switch::new("mcp-allow-all-commands")
        .small()
        .accessibility_label(cmd_scope)
        .checked(state.allow_all_commands)
        .on_change(move |enabled, window, cx| {
            let _ = cmd_scope_app.update(cx, |app, cx| {
                app.set_mcp_allow_all_commands(*enabled, window, cx)
            });
        });
    let buttons = div()
        .flex()
        .flex_wrap()
        .gap(px(8.))
        .child(copy_button(Format::Json))
        .child(copy_button(Format::Codex));
    let grants = div()
        .flex()
        .flex_wrap()
        .gap(px(8.))
        .child(
            compact_button(
                "mcp-allow-all",
                t("授权当前全部", "Allow existing SSH connections"),
            )
            .disabled(state.allow_all_ssh)
            .on_click(move |_, window, cx| {
                let _ =
                    grant_app.update(cx, |app, cx| app.set_all_mcp_connections(true, window, cx));
            }),
        )
        .child(
            compact_button("mcp-revoke-all", t("撤销手动授权", "Clear manual grants"))
                .disabled(state.allow_all_ssh)
                .on_click(move |_, window, cx| {
                    let _ = revoke_app
                        .update(cx, |app, cx| app.set_all_mcp_connections(false, window, cx));
                }),
        );
    let access = stack()
        .child(setting_row(theme, scope, all_ssh))
        .child(hint(t(
            "开启后共享现有和新增的 SSH 连接。已单独设置的模式仍生效，关闭后恢复原有手动授权。",
            "Share existing and future SSH connections. Individual modes still apply. Turn this off to restore manual grants.",
        )))
        .child(setting_row(theme, t("手动授权", "Manual access"), grants))
        .child(hint(if state.allow_all_ssh {
            t("关闭「全部允许 SSH 连接」后可调整手动授权。", "Turn off all-SSH access to manage individual grants.")
        } else {
            t("在连接管理中勾选一台或多台服务器，点击「MCP 访问」设置模式或撤销授权。表头全选只选中当前筛选结果。", "In Connections, select servers and use MCP access to choose a mode or revoke access. Select all applies to the filtered list.")
        }))
        .child(div().h(px(1.)).bg(theme.line_soft))
        .child(setting_row(theme, cmd_scope, all_cmds))
        .child(hint(t(
            "开启后，所有普通单行快捷命令和标准「切换用户」命令均可被 MCP 调用。桌面端通过 SSH 无回显输入密码。设为「放开」的服务器可自动提权执行。",
            "Expose all eligible single-line commands and standard switch-user commands to MCP. KunTerminal enters passwords over SSH with echo disabled. Servers set to Open can elevate and run commands automatically.",
        )))
        .child(div().h(px(1.)).bg(theme.line_soft))
        .child(setting_row(theme, t("全局默认模式", "Default policy"), policy_selector(theme, app, state.policy)))
        .child(hint(t(
            "更改默认模式只影响跟随全局的连接。单独设为「放开」的连接将继续自动批准操作。",
            "The default applies only to connections that follow it. Connections set to Open individually still approve operations automatically.",
        )))
        .child(hint(policy_hint(state.policy)).when(state.policy == McpPolicy::Open, |el| {
            el.text_color(theme.warning_text()).bg(theme.warning_soft).rounded(px(5.)).p(px(8.))
        }));
    let config = stack()
        .child(setting_row(theme, "stdio", buttons))
        .child(hint(t(
            "将配置合并到客户端的 MCP 设置中。Codex 使用 config.toml，其他支持 mcpServers 的客户端使用 JSON。",
            "Merge the configuration into your client settings. Use config.toml for Codex or JSON for clients that support mcpServers.",
        )))
        .child(hint(t(
            "可在上方开启「全部允许快捷命令」，或在快捷命令的更多菜单中单独允许普通命令与标准「切换用户」命令。需要确认的请求在 2 分钟后失效。",
            "Enable Allow all quick commands above, or allow plain and standard switch-user commands individually from each command’s menu. Approval requests expire after 2 minutes.",
        )))
        .child(hint(t(
            "客户端可能将服务器信息、检查结果和你同意分享的输出发送给云端模型。请勿在名称或命令中包含敏感信息。",
            "Clients may send server details, health checks, and output you share to cloud models. Keep sensitive data out of names and commands.",
        )));
    stack()
        .w_full()
        .gap(px(12.))
        .child(tab_bar)
        .child(setting_card(
            theme,
            t("MCP 服务", "MCP server"),
            service.into_any_element(),
        ))
        .child(setting_card(
            theme,
            t("访问控制", "Access control"),
            access.into_any_element(),
        ))
        .child(setting_card(
            theme,
            t("客户端配置", "Client configuration"),
            config.into_any_element(),
        ))
        .into_any_element()
}
