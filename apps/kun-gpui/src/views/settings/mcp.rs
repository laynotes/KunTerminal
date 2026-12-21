use super::*;
use crate::app::mcp::{State, t};
use crate::views::controls::{error_notification, notice_notification};
use gpui_kit::{ClipboardItem, component::WindowExt};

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
                "[mcp_servers.kunterminal]\ncommand = {path}\nargs = [\"--mcp-stdio\"]\ntool_timeout_sec = 90\n"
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

pub(super) fn render(theme: &KunTheme, app: WeakEntity<KunTerminalApp>, cx: &App) -> AnyElement {
    let state = cx.global::<State>();
    let hint = |text: &'static str| {
        div()
            .text_xs()
            .text_color(theme.secondary_text())
            .child(text)
    };
    let stack = || div().flex().flex_col().gap(px(10.)).min_w_0();
    let label = t("允许本机 AI 客户端接入", "Allow local AI clients");
    let toggle = Switch::new("mcp-enabled")
        .small()
        .accessibility_label(label)
        .checked(state.enabled)
        .on_change(move |enabled, window, cx| {
            let _ = app.update(cx, |app, cx| app.set_mcp(*enabled, window, cx));
        });
    let service = stack()
        .child(setting_row(theme, label, toggle))
        .child(status(state, theme))
        .child(hint(t(
            "同一系统用户下的本机客户端可在 KunTerminal 运行时查询已授权服务器。执行快捷命令需要逐次确认。",
            "Local clients under your OS account can check shared servers while KunTerminal runs. Each quick command requires confirmation here.",
        )));
    let buttons = div()
        .flex()
        .flex_wrap()
        .gap(px(8.))
        .child(copy_button(Format::Json))
        .child(copy_button(Format::Codex));
    let config = stack()
        .child(setting_row(theme, "stdio", buttons))
        .child(hint(t(
            "将配置合并到客户端的 MCP 设置中。Codex 使用 config.toml，其他支持 mcpServers 的客户端使用 JSON。",
            "Merge the configuration into your client settings. Use config.toml for Codex or JSON for clients that support mcpServers.",
        )))
        .child(hint(t(
            "右键 SSH 连接或多选后打开「MCP 访问」。在快捷命令的更多菜单中单独允许 MCP 调用。",
            "Grant MCP access from the SSH connection menu or the bulk menu. Allow actions separately from each quick command’s menu.",
        )))
        .child(hint(t(
            "客户端可能将共享名称和检查结果发送给云端模型。请勿在名称或命令中包含敏感信息。",
            "Clients can send shared names and results to a cloud model. Keep sensitive data out of names and commands.",
        )));
    let activity = stack()
        .child(hint(t(
            "仅保留本次应用运行期间最近 50 次调用，不记录命令正文或输出。",
            "The last 50 calls are kept in memory for this run. Command text and output are excluded.",
        )))
        .when(state.recent.is_empty(), |el| el.child(hint(t("暂无调用", "No calls yet"))))
        .children(state.recent.iter().map(|(time, record)| {
            let color = if record.status == "OK" { theme.accent_text() } else { theme.error_text() };
            div().flex().flex_wrap().gap(px(8.)).items_center().text_xs()
                .border_t_1().border_color(theme.line_soft).pt(px(8.))
                .child(div().text_color(theme.secondary_text()).child(time.clone()))
                .child(record.tool)
                .child(div().flex_1().min_w_0().truncate().child(record.server.clone().unwrap_or_default()))
                .child(div().text_color(color).child(record.status))
        }));
    stack()
        .w_full()
        .child(setting_card(
            theme,
            t("MCP 服务", "MCP server"),
            service.into_any_element(),
        ))
        .child(setting_card(
            theme,
            t("客户端配置", "Client configuration"),
            config.into_any_element(),
        ))
        .child(setting_card(
            theme,
            t("最近操作", "Recent activity"),
            activity.into_any_element(),
        ))
        .into_any_element()
}
