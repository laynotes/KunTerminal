use super::*;
use crate::app::diagnostics::DiagnosticsTab;
use crate::app::mcp::{State, policy_hint, t};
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

pub(super) fn render(theme: &KunTheme, app: WeakEntity<KunTerminalApp>, cx: &App) -> AnyElement {
    let state = cx.global::<State>();
    let hint = |text: &'static str| {
        div()
            .text_xs()
            .text_color(theme.secondary_text())
            .child(text)
    };
    let stack = || div().flex().flex_col().gap(px(10.)).min_w_0();

    let toggle_app = app.clone();
    let grant_app = app.clone();
    let revoke_app = app.clone();
    let cmd_scope_app = app.clone();
    let logs_app = app.clone();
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
            t(
                "关闭「全部允许 SSH 连接」后可调整手动授权。",
                "Turn off all-SSH access to manage individual grants.",
            )
        } else {
            t(
                "在连接管理中勾选一台或多台服务器，点击「MCP 访问」设置模式或撤销授权。表头全选只选中当前筛选结果。",
                "In Connections, select servers and use MCP access to choose a mode or revoke access. Select all applies to the filtered list.",
            )
        }))
        .child(div().h(px(1.)).bg(theme.line_soft))
        .child(setting_row(theme, cmd_scope, all_cmds))
        .child(hint(t(
            "开启后，所有普通单行快捷命令和标准「切换用户」命令均可被 MCP 调用。桌面端通过 SSH 无回显输入密码。设为「放开」的服务器可自动提权执行。",
            "Expose all eligible single-line commands and standard switch-user commands to MCP. KunTerminal enters passwords over SSH with echo disabled. Servers set to Open can elevate and run commands automatically.",
        )))
        .child(div().h(px(1.)).bg(theme.line_soft))
        .child(setting_row(
            theme,
            t("全局默认模式", "Default policy"),
            policy_selector(theme, app, state.policy),
        ))
        .child(hint(t(
            "更改默认模式只影响跟随全局的连接。单独设为「放开」的连接将继续自动批准操作。",
            "The default applies only to connections that follow it. Connections set to Open individually still approve operations automatically.",
        )))
        .child(
            hint(policy_hint(state.policy)).when(state.policy == McpPolicy::Open, |el| {
                el.text_color(theme.warning_text())
                    .bg(theme.warning_soft)
                    .rounded(px(5.))
                    .p(px(8.))
            }),
        );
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
    let logs = stack()
        .child(hint(t(
            "MCP 调用日志已改为独立持久化落盘至 logs/mcp/，并统一收口至「设置 / 诊断中心 / MCP 调用日志」。每次客户端 stdio 连接分配一个「链路 ID」（映射会话 ID），不记录输出正文。",
            "MCP call logs are now persisted separately under logs/mcp/ in Settings / Diagnostics / MCP call logs. Each client stdio connection gets a Trace ID (mapped to its session ID). Output text is not stored.",
        )))
        .child(
            div().flex().items_center().child(
                compact_button(
                    "mcp-open-call-logs",
                    t("前往诊断中心 · MCP 调用日志", "Open Diagnostics · MCP call logs"),
                )
                .primary()
                .icon(IconName::ArrowRight)
                .on_click(move |_, window, cx| {
                    let _ = logs_app.update(cx, |app, cx| {
                        app.open_diagnostics_tab(DiagnosticsTab::McpLogs, window, cx);
                    });
                }),
            ),
        );
    stack()
        .w_full()
        .gap(px(12.))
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
        .child(setting_card(
            theme,
            t("调用日志", "Call logs"),
            logs.into_any_element(),
        ))
        .into_any_element()
}
