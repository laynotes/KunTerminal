use super::*;
use crate::app::diagnostics::DiagnosticsTab;
use crate::app::mcp::{State, format_client_status, mask_token, policy_hint, preview, t};
use crate::views::controls::{error_notification, notice_notification, small_icon_button};
use gpui_kit::{ClipboardItem, component::WindowExt};
use kun_core::mcp::{HttpStatus, McpTransport};
use kun_proto::{DEFAULT_MCP_HTTP_BIND, McpPolicy};

#[derive(Clone, Copy)]
enum Format {
    Json,
    Codex,
    Curl,
}

fn encode_query_component(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for &b in input.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            use std::fmt::Write;
            let _ = write!(&mut out, "%{b:02X}");
        }
    }
    out
}

fn client_config(format: Format, state: &State) -> Option<String> {
    let custom_name = state.cfg_client_name.trim();
    if state.cfg_mode_http {
        let mut url = state.http_endpoint_url();
        if !custom_name.is_empty() {
            url.push_str("?client=");
            url.push_str(&encode_query_component(custom_name));
        }
        let tok = if state.cfg_inline_token && !state.http_token.is_empty() {
            state.http_token.clone()
        } else {
            "${KUN_MCP_TOKEN}".to_owned()
        };
        return match format {
            Format::Json => {
                let config = serde_json::json!({
                    "mcpServers": {
                        "kunterminal": {
                            "type": "http",
                            "url": url,
                            "headers": {
                                "Authorization": format!("Bearer {tok}")
                            }
                        }
                    }
                });
                serde_json::to_string_pretty(&config).ok()
            }
            Format::Codex => {
                let url_toml = serde_json::to_string(&url).ok()?;
                if state.cfg_inline_token && !state.http_token.is_empty() {
                    let bearer = serde_json::to_string(&format!("Bearer {}", state.http_token)).ok()?;
                    Some(format!(
                        "[mcp_servers.kunterminal]\nurl = {url_toml}\nhttp_headers = {{ Authorization = {bearer} }}\ntool_timeout_sec = 300\n"
                    ))
                } else {
                    Some(format!(
                        "[mcp_servers.kunterminal]\nurl = {url_toml}\nbearer_token_env_var = \"KUN_MCP_TOKEN\"\ntool_timeout_sec = 300\n"
                    ))
                }
            }
            Format::Curl => Some(format!(
                "curl -i -X POST \"{url}\" \\\n  -H \"Authorization: Bearer {tok}\" \\\n  -H \"Content-Type: application/json\" \\\n  -H \"Accept: application/json, text/event-stream\" \\\n  -d '{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}}'"
            )),
        };
    }

    let executable = std::env::current_exe().ok()?;
    let executable = executable.to_str()?;
    #[cfg(windows)]
    let executable = executable.strip_prefix(r"\\?\").unwrap_or(executable);
    let args: Vec<&str> = if custom_name.is_empty() {
        vec!["--mcp-stdio"]
    } else {
        vec!["--mcp-stdio", "--client-name", custom_name]
    };
    match format {
        Format::Json => {
            let config = serde_json::json!({
                "mcpServers": {
                    "kunterminal": { "command": executable, "args": args }
                }
            });
            serde_json::to_string_pretty(&config).ok()
        }
        Format::Codex => {
            // JSON quoting escapes backslashes and quotes in TOML basic strings.
            let path = serde_json::to_string(executable).ok()?;
            let args_toml = serde_json::to_string(&args).ok()?;
            Some(format!(
                "[mcp_servers.kunterminal]\ncommand = {path}\nargs = {args_toml}\ntool_timeout_sec = 300\n"
            ))
        }
        Format::Curl => None,
    }
}

fn copy_button(format: Format) -> impl IntoElement {
    let (id, label) = match format {
        Format::Json => ("mcp-copy", t("复制 JSON", "Copy JSON")),
        Format::Codex => ("mcp-copy-codex", t("复制 Codex 配置", "Copy for Codex")),
        Format::Curl => ("mcp-copy-curl", t("复制 curl 自检", "Copy curl check")),
    };
    compact_button(id, label)
        .icon(IconName::Copy)
        .on_click(move |_, window, cx| {
            let Some(text) = client_config(format, cx.global::<State>()) else {
                let message = t("无法获取配置内容", "Cannot build client configuration");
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
    } else {
        let mut channels = Vec::new();
        if state.http_enabled && matches!(state.http_status, HttpStatus::Listening { .. }) {
            channels.push("HTTP");
        }
        if state.stdio_enabled {
            channels.push("stdio");
        }
        let mode_str = if channels.is_empty() {
            t("无可用通道", "No active transport").to_owned()
        } else {
            channels.join(" + ")
        };
        let count = state.clients.len();
        let text = if count == 0 {
            if crate::i18n::english() {
                format!("Running ({mode_str}) · Waiting for clients")
            } else {
                format!("运行中（{mode_str}）· 等待客户端接入")
            }
        } else if crate::i18n::english() {
            format!("Running ({mode_str}) · Connected clients ({count})")
        } else {
            format!("运行中（{mode_str}）· 已连接 {count} 个客户端")
        };
        (text, theme.accent_text())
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

pub(super) fn render(
    theme: &KunTheme,
    preferences: &PreferenceInputs,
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

    // HTTP port conflict / bind error red banner (strictly shown here + Toast;
    // does NOT force the sidebar MCP icon to appear when 0 clients are connected).
    let http_error_banner = match &state.http_status {
        HttpStatus::Error {
            bind,
            port,
            message,
            addr_in_use,
        } if state.enabled && state.http_enabled => {
            let next_port = if *port < u16::MAX { *port + 1 } else { 39179 };
            let fix_app = app.clone();
            let detail = if *addr_in_use {
                if crate::i18n::english() {
                    format!(
                        "Streamable HTTP failed to bind {bind}:{port} (port already in use). stdio transport is unaffected."
                    )
                } else {
                    format!(
                        "Streamable HTTP 启动失败：端口 {port}（{bind}）已被占用。stdio 通道不受影响。"
                    )
                }
            } else if crate::i18n::english() {
                format!("Streamable HTTP failed on {bind}:{port}: {message}")
            } else {
                format!("Streamable HTTP 在 {bind}:{port} 启动失败：{message}")
            };
            Some(
                div()
                    .id("mcp-http-error-banner")
                    .w_full()
                    .p(px(10.))
                    .rounded(px(8.))
                    .bg(theme.danger_soft)
                    .border_1()
                    .border_color(theme.error_text())
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(200.))
                            .text_xs()
                            .text_color(theme.error_text())
                            .child(detail),
                    )
                    .when(*addr_in_use, |el| {
                        el.child(
                            compact_button(
                                "mcp-http-fix-port",
                                if crate::i18n::english() {
                                    format!("Switch to {next_port}")
                                } else {
                                    format!("切换到端口 {next_port}")
                                },
                            )
                            .on_click(move |_, window, cx| {
                                let _ = fix_app.update(cx, |app, cx| {
                                    app.set_mcp_http_port(next_port, window, cx)
                                });
                            }),
                        )
                    }),
            )
        }
        _ => None,
    };

    let toggle_app = app.clone();
    let stdio_app = app.clone();
    let http_app = app.clone();
    let bind_local_app = app.clone();
    let bind_lan_app = app.clone();
    let origin_strict_app = app.clone();
    let origin_add_app = app.clone();
    let origin_input = preferences.mcp_http_origin.clone();
    let progress_app = app.clone();
    let reveal_app = app.clone();
    let rotate_app = app.clone();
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

    let stdio_label = t("stdio 本机桥接", "stdio local bridge");
    let stdio_toggle = Switch::new("mcp-stdio-enabled")
        .small()
        .accessibility_label(stdio_label)
        .checked(state.stdio_enabled)
        .on_change(move |enabled, window, cx| {
            let _ = stdio_app.update(cx, |app, cx| app.set_mcp_stdio(*enabled, window, cx));
        });

    let http_label = t("Streamable HTTP 服务", "Streamable HTTP server");
    let http_toggle = Switch::new("mcp-http-enabled")
        .small()
        .accessibility_label(http_label)
        .checked(state.http_enabled)
        .on_change(move |enabled, window, cx| {
            let _ = http_app.update(cx, |app, cx| app.set_mcp_http(*enabled, window, cx));
        });

    let endpoint_url = state.http_endpoint_url();
    let endpoint_copy = endpoint_url.clone();
    let token_copy = state.http_token.clone();
    let token_display = if state.http_token.is_empty() {
        t("启用后自动生成", "Generated on enable").to_owned()
    } else if state.http_token_revealed {
        state.http_token.clone()
    } else {
        mask_token(&state.http_token)
    };

    let bind_selector = div()
        .flex()
        .flex_wrap()
        .gap(px(6.))
        .child(
            toggle_button(
                "mcp-http-bind-local",
                t("127.0.0.1（仅本机）", "127.0.0.1 (Local only)"),
                state.http_bind == DEFAULT_MCP_HTTP_BIND,
                theme,
            )
            .on_click(move |_, window, cx| {
                let _ = bind_local_app.update(cx, |app, cx| {
                    app.set_mcp_http_bind(DEFAULT_MCP_HTTP_BIND, window, cx)
                });
            }),
        )
        .child(
            toggle_button(
                "mcp-http-bind-lan",
                t("0.0.0.0（局域网 / WSL）", "0.0.0.0 (LAN / WSL)"),
                state.http_bind == "0.0.0.0",
                theme,
            )
            .on_click(move |_, window, cx| {
                let _ = bind_lan_app.update(cx, |app, cx| {
                    app.set_mcp_http_bind("0.0.0.0", window, cx)
                });
            }),
        );

    let origin_strict_toggle = Switch::new("mcp-http-origin-strict")
        .small()
        .accessibility_label(t("严格 Origin / Host 校验", "Strict Origin / Host check"))
        .checked(state.http_origin_strict)
        .on_change(move |strict, window, cx| {
            let _ = origin_strict_app
                .update(cx, |app, cx| app.set_mcp_http_origin_strict(*strict, window, cx));
        });

    let progress_toggle = Switch::new("mcp-progress-enabled")
        .small()
        .accessibility_label(t("SSE 进度通知", "SSE progress notifications"))
        .checked(state.progress_enabled)
        .on_change(move |enabled, window, cx| {
            let _ = progress_app
                .update(cx, |app, cx| app.set_mcp_progress_enabled(*enabled, window, cx));
        });

    let mut http_panel = div()
        .w_full()
        .p(px(10.))
        .rounded(px(8.))
        .bg(theme.canvas)
        .border_1()
        .border_color(theme.line_soft)
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(setting_row(
            theme,
            t("监听地址", "Bind address"),
            bind_selector,
        ))
        .when(state.http_bind == "0.0.0.0", |el| {
            el.child(
                div()
                    .p(px(8.))
                    .rounded(px(6.))
                    .bg(theme.warning_soft)
                    .text_xs()
                    .text_color(theme.warning_text())
                    .child(t(
                        "监听 0.0.0.0 后，同一局域网内持有 Bearer Token 的设备可访问共享服务器。建议配合防火墙/反代 TLS 并将敏感主机设为「严格」。",
                        "Listening on 0.0.0.0 exposes the endpoint to devices on your LAN with the Bearer token. Use firewall/TLS and keep sensitive servers in Strict mode.",
                    )),
            )
        })
        .child(setting_row(
            theme,
            t("监听端口与端点", "Port & endpoint"),
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .w(px(90.))
                        .child(Input::new(&preferences.mcp_http_port).small()),
                )
                .child(
                    div()
                        .font_family("JetBrains Mono")
                        .text_xs()
                        .text_color(theme.accent_text())
                        .child(endpoint_url),
                )
                .child(
                    compact_button("mcp-http-copy-url", t("复制地址", "Copy URL"))
                        .icon(IconName::Copy)
                        .on_click(move |_, window, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(endpoint_copy.clone()));
                            window.push_notification(
                                notice_notification(
                                    t("已复制 HTTP 端点", "HTTP endpoint copied"),
                                    cx,
                                ),
                                cx,
                            );
                        }),
                ),
        ))
        .child(div().h(px(1.)).bg(theme.line_soft))
        .child(setting_row(
            theme,
            t("Bearer Token 鉴权", "Bearer token"),
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.))
                .child(
                    div()
                        .px(px(8.))
                        .py(px(4.))
                        .rounded(px(5.))
                        .bg(theme.surface)
                        .border_1()
                        .border_color(theme.line_soft)
                        .font_family("JetBrains Mono")
                        .text_xs()
                        .text_color(theme.text)
                        .child(token_display),
                )
                .child(
                    compact_button(
                        "mcp-token-reveal",
                        if state.http_token_revealed {
                            t("隐藏", "Hide")
                        } else {
                            t("显示", "Reveal")
                        },
                    )
                    .on_click(move |_, _, cx| {
                        let _ = reveal_app.update(cx, |app, cx| app.toggle_mcp_token_revealed(cx));
                    }),
                )
                .child(
                    compact_button("mcp-token-copy", t("复制", "Copy"))
                        .disabled(state.http_token.is_empty())
                        .on_click(move |_, window, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(token_copy.clone()));
                            window.push_notification(
                                notice_notification(
                                    t("已复制 Bearer Token", "Bearer token copied"),
                                    cx,
                                ),
                                cx,
                            );
                        }),
                )
                .child(
                    compact_button("mcp-token-rotate", t("轮换 Token", "Rotate token"))
                        .on_click(move |_, window, cx| {
                            let _ = rotate_app
                                .update(cx, |app, cx| app.rotate_mcp_http_token(window, cx));
                        }),
                ),
        ))
        .child(div().h(px(1.)).bg(theme.line_soft))
        .child(setting_row(
            theme,
            t("严格 Origin / Host 校验", "Strict Origin / Host check"),
            origin_strict_toggle,
        ))
        .child(hint(t(
            "防 DNS Rebinding / CSRF：默认拦截所有带非白名单 Origin 或伪造 Host 的请求（返回 403 并记入调用日志）。",
            "Protects against DNS rebinding and CSRF: rejects requests with non-allowlisted Origin or invalid Host (HTTP 403, logged).",
        )));

    if state.http_origin_strict {
        let mut wl = div().flex().flex_wrap().items_center().gap(px(6.));
        for (idx, origin) in state.http_allowed_origins.iter().enumerate() {
            let origin_str = origin.clone();
            let remove_app = app.clone();
            wl = wl.child(
                div()
                    .px(px(7.))
                    .py(px(2.))
                    .rounded(px(5.))
                    .bg(theme.surface)
                    .border_1()
                    .border_color(theme.line_soft)
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(
                        div()
                            .font_family("JetBrains Mono")
                            .text_size(px(11.))
                            .child(origin_str.clone()),
                    )
                    .child(
                        compact_button(
                            SharedString::from(format!("mcp-origin-rm-{idx}")),
                            "×",
                        )
                        .on_click(move |_, window, cx| {
                            let _ = remove_app.update(cx, |app, cx| {
                                app.remove_mcp_http_origin(&origin_str, window, cx)
                            });
                        }),
                    ),
            );
        }
        http_panel = http_panel.child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(180.))
                                .child(Input::new(&preferences.mcp_http_origin).small()),
                        )
                        .child(
                            compact_button("mcp-origin-add", t("添加白名单", "Add origin"))
                                .on_click(move |_, window, cx| {
                                    let value = origin_input.read(cx).value().to_string();
                                    let added = origin_add_app
                                        .update(cx, |app, cx| {
                                            app.add_mcp_http_origin(value, window, cx)
                                        })
                                        .unwrap_or(false);
                                    if added {
                                        origin_input
                                            .update(cx, |s, cx| s.set_value("", window, cx));
                                    }
                                }),
                        ),
                )
                .when(!state.http_allowed_origins.is_empty(), |el| el.child(wl)),
        );
    }

    http_panel = http_panel
        .child(div().h(px(1.)).bg(theme.line_soft))
        .child(setting_row(
            theme,
            t("SSE 进度通知", "SSE progress notifications"),
            progress_toggle,
        ))
        .child(hint(t(
            "文件传输与审批排队等待期间按 progressToken 推送实时进度心跳，防止客户端超时。",
            "Streams notifications/progress during file transfers and queued approvals to prevent client timeouts.",
        )));

    let mut service = stack()
        .child(setting_row(theme, label, toggle))
        .child(status(state, theme))
        .child(hint(t(
            "仅在服务开启且有客户端接入（或存在待审批请求）时，左侧栏底部会显示 MCP 快捷入口图标。",
            "The bottom-left sidebar MCP icon appears only while enabled with connected clients or pending approvals.",
        )))
        .child(div().h(px(1.)).bg(theme.line_soft))
        .child(setting_row(theme, stdio_label, stdio_toggle))
        .child(hint(t(
            "通过 --mcp-stdio 与本地回环 IPC 接入，兼容现有配置。",
            "Connect via --mcp-stdio and local loopback IPC (compatible with existing configs).",
        )))
        .child(div().h(px(1.)).bg(theme.line_soft))
        .child(setting_row(theme, http_label, http_toggle))
        .child(hint(t(
            "由桌面端直接提供 /mcp 端点（支持 JSON 与 SSE），适合 Web / WSL / 容器客户端且不阻塞 Windows 更新。",
            "Hosts /mcp directly in the desktop app (JSON + SSE), ideal for Web/WSL/container clients without holding child processes.",
        )));
    if state.enabled && state.http_enabled {
        service = service.child(http_panel);
    }

    // Online clients card (visible when enabled)
    let clients_card = if state.enabled {
        let idle_count = state.idle_http_count();
        let clear_idle_app = app.clone();
        let mut right_meta = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(format!(
                "{}: {}/16",
                t("SSH 会话/终端槽位", "SSH slots"),
                state.live_slots
            ));
        if idle_count > 0 {
            right_meta = right_meta.child(
                compact_button(
                    "mcp-clear-idle",
                    if crate::i18n::english() {
                        format!("Clear idle ({idle_count})")
                    } else {
                        format!("清理空闲 ({idle_count})")
                    },
                )
                .on_click(move |_, _, cx| {
                    let _ = clear_idle_app
                        .update(cx, |app, cx| app.disconnect_idle_mcp_clients(cx));
                }),
            );
        }
        let mut body = stack().child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .text_xs()
                .text_color(theme.secondary_text())
                .child(t(
                    "可点击右侧图标单独断开连接（无 SSH 槽位的空闲 HTTP 会话 3 分钟自动清理）；断开 stdio 会通知对应桥接进程退出。",
                    "Use the disconnect icon to revoke a client (idle stateless HTTP sessions auto-expire in 3m); disconnecting stdio signals the bridge process to exit.",
                ))
                .child(right_meta),
        );
        if state.clients.is_empty() {
            body = body.child(
                div()
                    .p(px(10.))
                    .rounded(px(7.))
                    .bg(theme.canvas)
                    .border_1()
                    .border_color(theme.line_soft)
                    .text_xs()
                    .text_color(theme.secondary_text())
                    .child(t(
                        "当前无已连接客户端（左下角侧栏 MCP 图标已自动隐藏）。",
                        "No connected clients (sidebar MCP icon is hidden).",
                    )),
            );
        } else {
            let ordered_clients = state
                .clients
                .iter()
                .filter(|c| crate::app::mcp::is_client_active(c))
                .chain(
                    state
                        .clients
                        .iter()
                        .filter(|c| !crate::app::mcp::is_client_active(c)),
                );
            for (idx, client) in ordered_clients.enumerate() {
                let transport_badge = match client.transport {
                    McpTransport::Http => "Streamable HTTP",
                    McpTransport::Stdio => "stdio",
                };
                let (status_line, is_active) = format_client_status(client);
                let mut row = div()
                    .p(px(9.))
                    .rounded(px(7.))
                    .bg(theme.canvas)
                    .border_1()
                    .border_color(theme.line_soft)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(3.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .min_w_0()
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .size(px(6.))
                                            .rounded_full()
                                            .bg(if is_active {
                                                theme.accent_text()
                                            } else {
                                                theme.muted
                                            }),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.text)
                                            .child(preview(&client.name, false)),
                                    )
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .px(px(5.))
                                            .py(px(1.))
                                            .rounded(px(4.))
                                            .bg(theme.primary_soft)
                                            .text_size(px(10.5))
                                            .text_color(theme.accent_text())
                                            .child(transport_badge),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.))
                                    .pl(px(12.))
                                    .min_w_0()
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .font_family("JetBrains Mono")
                                            .text_size(px(10.5))
                                            .text_color(theme.secondary_text())
                                            .child(client.session.clone()),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_xs()
                                            .text_color(theme.secondary_text())
                                            .child(format!("· {status_line}")),
                                    ),
                            ),
                    );
                if client.can_disconnect {
                    let cid = client.id.clone();
                    let kick_app = app.clone();
                    let disconnect_tip = match client.transport {
                        McpTransport::Http => t("断开此 HTTP 会话", "Disconnect HTTP session"),
                        McpTransport::Stdio => t("断开此 stdio 客户端", "Disconnect stdio client"),
                    };
                    row = row.child(
                        small_icon_button(
                            SharedString::from(format!("mcp-kick-{idx}")),
                            IconName::Unlink,
                            disconnect_tip,
                        )
                        .text_color(theme.secondary_text())
                        .tint(theme.danger_soft, theme.error_text())
                        .on_click(move |_, _, cx| {
                            let _ = kick_app.update(cx, |app, cx| {
                                app.disconnect_mcp_client(cid.clone(), cx)
                            });
                        }),
                    );
                }
                body = body.child(row);
            }
        }
        Some(setting_card(
            theme,
            t("已连接客户端", "Connected clients"),
            body.into_any_element(),
        ))
    } else {
        None
    };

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

    let cfg_http_app = app.clone();
    let cfg_stdio_app = app.clone();
    let cfg_inline_app = app.clone();
    let cfg_mode_switch = div()
        .flex()
        .flex_wrap()
        .gap(px(6.))
        .child(
            toggle_button(
                "mcp-cfg-mode-http",
                "Streamable HTTP",
                state.cfg_mode_http,
                theme,
            )
            .on_click(move |_, _, cx| {
                let _ = cfg_http_app.update(cx, |app, cx| app.set_mcp_cfg_mode_http(true, cx));
            }),
        )
        .child(
            toggle_button(
                "mcp-cfg-mode-stdio",
                "stdio",
                !state.cfg_mode_http,
                theme,
            )
            .on_click(move |_, _, cx| {
                let _ = cfg_stdio_app.update(cx, |app, cx| app.set_mcp_cfg_mode_http(false, cx));
            }),
        );

    let mut buttons = div()
        .flex()
        .flex_wrap()
        .gap(px(8.))
        .child(copy_button(Format::Json))
        .child(copy_button(Format::Codex));
    if state.cfg_mode_http {
        buttons = buttons.child(copy_button(Format::Curl));
    }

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
            policy_selector(theme, app.clone(), state.policy),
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

    let mut config = stack()
        .child(setting_row(
            theme,
            t("接入方式", "Transport"),
            cfg_mode_switch,
        ))
        .child(setting_row(
            theme,
            t("接入方名称（可选）", "Client name (optional)"),
            div()
                .w(px(240.))
                .child(Input::new(&preferences.mcp_cfg_client_name).small()),
        ))
        .when(state.cfg_mode_http, |el| {
            let inline_toggle = Switch::new("mcp-cfg-inline-token")
                .small()
                .accessibility_label(t("在配置中内联明文 Token", "Inline plaintext token"))
                .checked(state.cfg_inline_token)
                .on_change(move |checked, _, cx| {
                    let _ = cfg_inline_app
                        .update(cx, |app, cx| app.set_mcp_cfg_inline_token(*checked, cx));
                });
            el.child(setting_row(
                theme,
                t("复制时内联明文 Token", "Inline plaintext token when copying"),
                inline_toggle,
            ))
        })
        .child(setting_row(
            theme,
            if state.cfg_mode_http {
                "Streamable HTTP"
            } else {
                "stdio"
            },
            buttons,
        ));
    if let Some(snippet) = client_config(Format::Json, state) {
        config = config.child(
            div()
                .w_full()
                .p(px(9.))
                .rounded(px(7.))
                .bg(theme.canvas)
                .border_1()
                .border_color(theme.line_soft)
                .font_family("JetBrains Mono")
                .text_size(px(11.5))
                .text_color(theme.text)
                .whitespace_normal()
                .child(snippet),
        );
    }
    config = config
        .child(hint(t(
            "将配置合并到客户端的 MCP 设置中。HTTP 支持 ?client= 参数或 X-Kun-Client-Name 请求头自定义名称；stdio 支持 --client-name 参数；留空时自动使用客户端上报的名称。",
            "Merge the configuration into your client settings. HTTP accepts ?client= or X-Kun-Client-Name header; stdio accepts --client-name; when empty, the client-reported name is used.",
        )))
        .child(hint(t(
            "并发审批请求会进入队列（每项 2 分钟内有效），不再直接返回 BUSY。可在弹窗中点击「收起到侧栏」稍后处理。",
            "Concurrent approval requests enter a queue (each expires after 2 minutes) instead of failing with BUSY. Minimize the dialog to handle later from the sidebar.",
        )));

    let logs_card = div()
        .p(px(16.0))
        .rounded(px(8.0))
        .bg(theme.surface)
        .border_1()
        .border_color(theme.line)
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme.text)
                        .child(t("调用日志", "Call logs")),
                )
                .child(
                    compact_button("mcp-open-call-logs", t("调用日志", "Call logs"))
                        .primary()
                        .icon(IconName::ArrowRight)
                        .on_click(move |_, window, cx| {
                            let _ = logs_app.update(cx, |app, cx| {
                                app.open_diagnostics_tab(DiagnosticsTab::McpLogs, window, cx);
                            });
                        }),
                ),
        )
        .child(hint(t(
            "MCP 调用日志（含 HTTP/stdio 传输通道、排队耗时与 401/403 安全拦截记录）统一收口至「设置 / 诊断中心 / MCP 调用日志」。",
            "MCP call logs (including HTTP/stdio transport, queue wait time, and 401/403 security blocks) are persisted under Settings / Diagnostics / MCP call logs.",
        )));

    let mut page = stack().w_full().gap(px(12.));
    if let Some(banner) = http_error_banner {
        page = page.child(banner);
    }
    page = page.child(setting_card(
        theme,
        t("MCP 服务", "MCP server"),
        service.into_any_element(),
    ));
    if let Some(card) = clients_card {
        page = page.child(card);
    }
    page.child(setting_card(
        theme,
        t("访问控制", "Access control"),
        access.into_any_element(),
    ))
    .child(setting_card(
        theme,
        t("客户端配置", "Client configuration"),
        config.into_any_element(),
    ))
    .child(logs_card)
    .into_any_element()
}
