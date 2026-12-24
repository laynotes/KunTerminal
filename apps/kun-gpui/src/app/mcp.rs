//! One broker for all windows. Desktop prompts have no counterpart in the MCP API.
use std::time::Duration;

use gpui_kit::{
    App, Context, Global, PromptLevel, SharedString, Window,
    base::TestSupportExt,
    component::{
        ActiveTheme, WindowExt,
        button::ButtonVariants,
        dialog::{DialogEntrance, DialogId},
        input::{Textarea, TextareaState},
    },
    div,
    prelude::*,
    px,
};
use kun_core::mcp::{Approval, ApprovalKind, Event, Service};
use kun_proto::{McpPolicy, Settings};

use super::{KunTerminalApp, MainTab, SettingsTab};
use crate::{
    persistence::DesktopRuntime,
    views::controls::{action_button, error_notification},
};

pub(crate) fn t(zh: &'static str, en: &'static str) -> &'static str {
    if crate::i18n::english() { en } else { zh }
}

pub(crate) fn policy_label(policy: McpPolicy) -> &'static str {
    match policy {
        McpPolicy::Strict => t("严格", "Strict"),
        McpPolicy::Standard => t("标准", "Standard"),
        McpPolicy::Open => t("放开", "Open"),
    }
}

pub(crate) fn policy_hint(policy: McpPolicy) -> &'static str {
    match policy {
        McpPolicy::Strict => t(
            "执行命令、读写或传输文件、查看服务日志、打开交互终端及发送输入均需逐次确认。",
            "Confirm commands, file reads, writes and transfers, journal queries, opening interactive terminals and sending input.",
        ),
        McpPolicy::Standard => t(
            "仅在覆盖文件、打开交互终端、发送终端输入或执行高风险命令时确认。读取文件和日志、新建文件、传输到新路径及常用只读命令自动执行。",
            "Confirm overwrites, interactive terminals and input, and higher-risk commands. File and journal reads, new files, transfers to new paths and routine read-only commands run automatically.",
        ),
        McpPolicy::Open => t(
            "自动批准所有可用操作，包括执行命令、传输和覆盖文件。客户端拥有已共享 SSH 账号的操作权限，请仅接入可信客户端。",
            "All available operations run automatically, including commands, transfers and file replacement. Only connect trusted clients with the privileges of the shared SSH accounts.",
        ),
    }
}

pub(crate) fn tool_label(tool: &str) -> &'static str {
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

#[derive(Default)]
pub(crate) struct State {
    pub enabled: bool,
    pub allow_all_ssh: bool,
    pub allow_all_commands: bool,
    pub policy: McpPolicy,
    access_revision: u64,
    pub logs_revision: u64,
    pub clients: usize,
    pub service: Option<Service>,
    generation: u64,
    prompting: bool,
}

impl Global for State {}

impl State {
    fn sync_settings(&self, settings: &mut Settings) {
        settings.mcp_enabled = self.enabled;
        settings.mcp_allow_all_ssh = self.allow_all_ssh;
        settings.mcp_allow_all_commands = self.allow_all_commands;
        settings.mcp_policy = self.policy;
    }
}

pub(super) fn register_window(settings: &mut Settings, cx: &mut Context<KunTerminalApp>) {
    if !cx.has_global::<State>() {
        cx.set_global(State {
            allow_all_ssh: settings.mcp_allow_all_ssh,
            allow_all_commands: settings.mcp_allow_all_commands,
            policy: settings.mcp_policy,
            ..Default::default()
        });
        if settings.mcp_enabled {
            start(cx);
        }
    }
    cx.global::<State>().sync_settings(settings);
    let mut seen_logs_revision = cx.global::<State>().logs_revision;
    cx.observe_global::<State>(move |app, cx| {
        let state = cx.global::<State>();
        let logs_changed = state.logs_revision != seen_logs_revision;
        seen_logs_revision = state.logs_revision;
        let settings = &mut app.config_info.state.settings;
        let access_changed = settings.mcp_allow_all_ssh != state.allow_all_ssh
            || settings.mcp_allow_all_commands != state.allow_all_commands
            || settings.mcp_policy != state.policy;
        state.sync_settings(settings);
        if logs_changed
            && app.current_tab == MainTab::Settings
            && app.settings_tab == SettingsTab::Diagnostics
        {
            app.refresh_call_logs(cx);
        }
        if access_changed
            || (app.current_tab == MainTab::Settings && app.settings_tab == SettingsTab::Mcp)
        {
            cx.notify();
        }
    })
    .detach();
}

pub(crate) fn stop(cx: &mut App) {
    if cx.has_global::<State>() {
        let state = cx.global_mut::<State>();
        state.generation += 1;
        state.clients = 0;
        state.enabled = false;
        state.service = None;
    }
}

fn start(cx: &mut App) {
    let config = cx.global::<DesktopRuntime>().config.clone();
    let state = cx.global_mut::<State>();
    state.enabled = true;
    let Ok((service, events)) = Service::start(config) else {
        return;
    };
    state.service = Some(service);
    let generation = state.generation;
    cx.spawn(async move |cx| {
        while let Ok(event) = events.recv().await {
            let active = cx.update(|cx| {
                if cx.global::<State>().generation != generation {
                    return false;
                }
                match event {
                    Event::Clients(n) => cx.global_mut::<State>().clients = n,
                    Event::Confirm(request) => confirm(request, cx),
                    Event::Record(_) => {
                        let state = cx.global_mut::<State>();
                        state.logs_revision = state.logs_revision.wrapping_add(1);
                    }
                }
                true
            });
            if !active {
                break;
            }
        }
    })
    .detach();
}

/// Render untrusted text literally in its own box. A terminal escape, a bidi
/// override or an embedded line break in a path must not change the labels.
pub(crate) fn preview(value: &str, multiline: bool) -> String {
    let mut text = String::with_capacity(value.len());
    for ch in value.chars() {
        if multiline && ch == '\n' {
            text.push(ch);
        } else if ch.is_control()
            || matches!(ch,
                '\u{ad}' | '\u{061c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' |
                '\u{2060}'..='\u{206f}' | '\u{feff}'
            )
        {
            text.extend(ch.escape_unicode());
        } else {
            text.push(ch);
        }
    }
    text
}

struct Review {
    title: String,
    fields: Vec<(&'static str, String)>,
    file_content: Option<String>,
    warning: String,
    deny: &'static str,
    allow: &'static str,
}

impl Review {
    fn new(server: &str, endpoint: &str, production: bool, kind: &ApprovalKind) -> Self {
        let mut fields = vec![
            (t("服务器", "Server"), preview(server, false)),
            (t("登录目标", "SSH endpoint"), preview(endpoint, false)),
        ];
        let deny = t("拒绝", "Deny");
        let run = t("仅执行一次", "Run once");
        let mut file_content = None;
        let (title, warning, allow) = match kind {
            ApprovalKind::Action {
                command,
                switch_user,
                in_terminal,
            } => {
                fields.push((t("快捷命令", "Quick command"), preview(command, false)));
                if let Some((action_name, target)) = switch_user {
                    fields.push((
                        t("切换目标用户", "Switch to user"),
                        format!("{} ({target})", preview(action_name, false)),
                    ));
                }
                let msg = if *in_terminal {
                    t(
                        "请核对目标和命令。它将在已打开的交互式终端中执行，过滤后的输出会返回给客户端。",
                        "Check the target and command. It will run in the open interactive terminal and filtered output will be returned to the client.",
                    )
                } else if switch_user.is_some() {
                    t(
                        "请核对服务器、目标用户和命令。桌面端通过 SSH 无回显输入密码，以目标用户身份运行命令。客户端仅收到执行状态。",
                        "Check the server, target user and command. KunTerminal enters the password over SSH with echo disabled and runs the command as the target user. The client receives only the exit status.",
                    )
                } else {
                    t(
                        "请核对目标和命令。客户端只会收到执行状态。",
                        "Check the target and command. Only the execution status will be returned.",
                    )
                };
                (
                    t("MCP 请求执行快捷命令", "MCP quick command request").to_owned(),
                    msg.to_owned(),
                    run,
                )
            }
            ApprovalKind::Exec {
                command,
                return_output,
                sensitive,
                switch_user,
            } => {
                fields.push((t("临时命令", "One-off command"), preview(command, false)));
                if let Some((action_name, target)) = switch_user {
                    fields.push((
                        t("切换目标用户", "Switch to user"),
                        format!("{} ({target})", preview(action_name, false)),
                    ));
                }
                let account = if switch_user.is_some() {
                    t(
                        "命令将以目标用户身份运行。桌面端通过 SSH 无回显输入密码，密码不会发送给客户端。",
                        "The command runs as the target user. KunTerminal enters the password over SSH with echo disabled and does not share it with the client.",
                    )
                } else {
                    t(
                        "命令将以当前 SSH 账号运行。",
                        "The command runs as the SSH user.",
                    )
                };
                let risk = t(
                    "请核对完整命令。它可能修改服务器或向外发送数据。",
                    "Check the full command. It may modify the server or send data externally.",
                );
                let output = if *return_output {
                    t(
                        "客户端将收到执行状态和合并输出（最多 16 KiB）。",
                        "The client receives the exit status and combined output (up to 16 KiB).",
                    )
                } else {
                    t(
                        "客户端仅收到执行状态。",
                        "The client receives only the exit status.",
                    )
                };
                let mut warning = format!("{account} {risk} {output}");
                if *sensitive {
                    warning.push(' ');
                    warning.push_str(t(
                        "命令可能包含凭据或敏感内容，请特别核对。",
                        "The command may contain credentials or sensitive data. Check it carefully.",
                    ));
                }
                (
                    t("MCP 请求执行临时命令", "MCP one-off command request").to_owned(),
                    warning,
                    run,
                )
            }
            ApprovalKind::Upload {
                local_path,
                remote_path,
                overwrite,
            } => {
                fields.push((t("本机文件", "Local file"), preview(local_path, false)));
                fields.push((
                    t("远端目标文件", "Remote destination file"),
                    preview(remote_path, false),
                ));
                let (warning, allow) = if *overwrite {
                    (
                        t(
                            "允许覆盖。将把本机文件发送到此服务器，远端同名文件的原内容可能丢失。",
                            "Overwrite enabled. The local file will be sent to this server. Existing content at the destination may be lost.",
                        ),
                        t("上传并允许覆盖", "Upload and allow overwrite"),
                    )
                } else {
                    (
                        t(
                            "禁止覆盖。将把本机文件发送到此服务器，目标文件存在时停止。",
                            "Overwrite disabled. The local file will be sent to this server only if the destination does not exist.",
                        ),
                        t("仅上传一次", "Upload once"),
                    )
                };
                (
                    t("MCP 请求上传文件", "MCP file upload request").to_owned(),
                    warning.to_owned(),
                    allow,
                )
            }
            ApprovalKind::ReadFile {
                remote_path,
                max_bytes,
            } => {
                fields.push((t("远端文件", "Remote file"), preview(remote_path, false)));
                fields.push((
                    t("读取上限（字节）", "Read limit (bytes)"),
                    max_bytes.to_string(),
                ));
                (
                    t("MCP 请求读取远端文件", "MCP file read request").to_owned(),
                    t(
                        "将把此文件开头的文本原样返回给客户端。请先确认文件中没有不应共享的信息。",
                        "The client will receive the original text from the start of this file. Check that it is safe to share.",
                    )
                    .to_owned(),
                    t("仅读取一次", "Read once"),
                )
            }
            ApprovalKind::WriteFile {
                remote_path,
                bytes,
                preview: content,
                overwrite,
            } => {
                fields.push((
                    t("远端目标文件", "Remote destination file"),
                    preview(remote_path, false),
                ));
                fields.push((
                    t("写入大小（字节）", "Write size (bytes)"),
                    bytes.to_string(),
                ));
                file_content = Some(preview(content, true));
                let (warning, allow) = if *overwrite {
                    (
                        t(
                            "允许覆盖。若远端文件已存在，写入将替换其全部内容。",
                            "Overwrite enabled. This will replace the entire contents of an existing remote file.",
                        ),
                        t("写入并允许覆盖", "Write and allow overwrite"),
                    )
                } else {
                    (
                        t(
                            "仅新建文件。若远端文件已存在，将停止写入。",
                            "Create a new file only. Writing stops if the remote file already exists.",
                        ),
                        t("仅新建文件", "Create file only"),
                    )
                };
                (
                    t("MCP 请求写入远端文件", "MCP file write request").to_owned(),
                    warning.to_owned(),
                    allow,
                )
            }
            ApprovalKind::Download {
                remote_path,
                local_path,
                overwrite,
            } => {
                fields.push((t("远端文件", "Remote file"), preview(remote_path, false)));
                fields.push((
                    t("本机保存位置", "Local save path"),
                    preview(local_path, false),
                ));
                let (warning, allow) = if *overwrite {
                    (
                        t(
                            "允许覆盖。将把远端文件下载到此电脑，本机同名文件的原内容可能丢失。",
                            "Overwrite enabled. The remote file will be downloaded to this computer. Existing content at the local destination may be lost.",
                        ),
                        t("下载并允许覆盖", "Download and allow overwrite"),
                    )
                } else {
                    (
                        t(
                            "禁止覆盖。将把远端文件下载到此电脑，本机文件已存在时停止。",
                            "Overwrite disabled. The remote file will be downloaded only if the local destination does not exist.",
                        ),
                        t("仅下载一次", "Download once"),
                    )
                };
                (
                    t("MCP 请求下载文件", "MCP file download request").to_owned(),
                    warning.to_owned(),
                    allow,
                )
            }
            ApprovalKind::Journal { unit, lines } => {
                fields.push((t("服务单元", "Service unit"), preview(unit, false)));
                fields.push((t("日志行数", "Journal lines"), lines.to_string()));
                (
                    t("MCP 请求读取服务日志", "MCP journal request").to_owned(),
                    t(
                        "将读取该服务最近的日志，经过滤后的内容会返回给客户端。",
                        "The most recent journal lines for this service will be read. Filtered content is returned to the client.",
                    )
                    .to_owned(),
                    t("仅读取一次", "Read once"),
                )
            }
            ApprovalKind::TerminalOpen { switch_user } => {
                let warning = if let Some((action_name, target)) = switch_user {
                    fields.push((
                        t("切换目标用户", "Switch to user"),
                        format!("{} ({target})", preview(action_name, false)),
                    ));
                    t(
                        "将在此服务器上打开交互式 shell 并切换到目标用户。桌面端通过 SSH 无回显输入密码，客户端只收到过滤后的输出。",
                        "An interactive shell will open on this server and switch to the target user. KunTerminal enters the password over SSH with echo disabled. The client receives filtered output.",
                    )
                } else {
                    t(
                        "将在此服务器上打开一个交互式 shell。之后的每次输入都需要单独确认，输出经过滤后返回。",
                        "An interactive shell will be opened on this server. Every input afterwards requires its own confirmation, and output is filtered before being returned.",
                    )
                };
                (
                    t("MCP 请求打开交互式终端", "MCP terminal request").to_owned(),
                    warning.to_owned(),
                    t("打开终端", "Open terminal"),
                )
            }
            ApprovalKind::SwitchUser {
                action_name,
                target_user,
            } => {
                fields.push((
                    t("切换用户命令", "Switch-user command"),
                    preview(action_name, false),
                ));
                fields.push((t("目标用户", "Target user"), preview(target_user, false)));
                (
                    t("MCP 请求切换终端用户", "MCP switch-user request").to_owned(),
                    t(
                        "将在已打开的交互式终端中切换到目标用户。桌面端通过 SSH 无回显输入密码，密码不会发送给客户端。",
                        "KunTerminal will switch to the target user in the open terminal and enter the password over SSH with echo disabled. It does not share the password with the client.",
                    )
                    .to_owned(),
                    t("切换用户", "Switch user"),
                )
            }
            ApprovalKind::TerminalInput { input } => {
                fields.push((t("终端输入", "Terminal input"), preview(input, true)));
                (
                    t("MCP 请求向终端发送输入", "MCP terminal input request").to_owned(),
                    t(
                        "该文本将原样发送到已打开的终端，可能执行命令或修改服务器。",
                        "This text is sent verbatim to an open terminal and may run commands or modify the server.",
                    )
                    .to_owned(),
                    t("发送一次", "Send once"),
                )
            }
        };
        let title = if production {
            format!("{} · {title}", t("生产环境", "Production"))
        } else {
            title.to_owned()
        };
        Self {
            title,
            fields,
            file_content,
            warning,
            deny,
            allow,
        }
    }

    fn open(self, window: &mut Window, cx: &mut App) -> (DialogId, async_channel::Receiver<bool>) {
        let (send, receive) = async_channel::bounded(1);
        // Keep large writes in a persistent, scrollable viewport instead of
        // laying out and cloning up to 64 KiB as a new paragraph each frame.
        let content = self.file_content.map(|text| {
            cx.new(|cx| {
                TextareaState::new(window, cx)
                    .soft_wrap(false)
                    .default_value(text)
            })
        });
        let id = window.open_dialog(cx, move |dialog, _, cx| {
            // Dialog's body scrolls independently. Wrap long lines and keep
            // both decisions outside the scroll area, including on small screens.
            let theme = cx.theme();
            let body = div()
                .w_full()
                .min_w_0()
                .flex_shrink_0()
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(
                    div()
                        .text_sm()
                        .whitespace_normal()
                        .child(self.warning.clone()),
                )
                .children(self.fields.iter().enumerate().map(|(i, (label, value))| {
                    div()
                        .flex()
                        .flex_col()
                        .flex_shrink_0()
                        .w_full()
                        .min_w_0()
                        .gap(px(4.))
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(*label),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("mcp-value-{i}")))
                                .test_support()
                                .w_full()
                                .min_w_0()
                                .p(px(8.))
                                .rounded(px(5.))
                                .bg(theme.muted)
                                .text_size(px(13.))
                                .line_height(px(19.))
                                .font_family("JetBrains Mono")
                                .font_features(crate::terminal_fonts::grid_features())
                                .whitespace_normal()
                                .child(value.clone()),
                        )
                }))
                .when_some(content.as_ref(), |el, state| {
                    let label = t("完整写入内容", "Full file contents");
                    el.child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(label),
                    )
                    .child(
                        div()
                            .id("mcp-file-content")
                            .test_support()
                            .w_full()
                            .min_w_0()
                            .flex_shrink_0()
                            .child(
                                Textarea::new(state)
                                    .aria_label(label)
                                    .readonly(true)
                                    .h(px(180.))
                                    .font_family("JetBrains Mono")
                                    .font_features(crate::terminal_fonts::grid_features()),
                            ),
                    )
                });
            let no = send.clone();
            let yes = send.clone();
            let closed = send.clone();
            let footer =
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(t("2 分钟内有效", "Expires in 2 minutes")),
                    )
                    .child(action_button("mcp-deny", self.deny).primary().on_click(
                        move |_, _, _| {
                            let _ = no.try_send(false);
                        },
                    ))
                    .child(
                        action_button("mcp-allow", self.allow).on_click(move |_, _, _| {
                            let _ = yes.try_send(true);
                        }),
                    );
            // No approval shortcut. Enter on the dialog, Escape, and closing
            // the window cannot authorize anything. Only the allow button can.
            dialog
                .centered()
                .entrance(DialogEntrance::None)
                .w(px(640.))
                .title(self.title.clone())
                .close_button(false)
                .overlay_closable(false)
                .on_ok(|_, _, _| true)
                .on_close(move |_, _, _| {
                    let _ = closed.try_send(false);
                })
                .child(body)
                .footer(footer)
        });
        (id, receive)
    }
}

fn confirm(request: Approval, cx: &mut App) {
    if !request.pending() {
        return;
    }
    if cx.global::<State>().prompting {
        request.busy();
        return;
    }
    let Some(handle) = cx
        .active_window()
        .or_else(|| cx.windows().into_iter().next())
    else {
        return; // fail closed while resident with no approval surface
    };
    let review = Review::new(
        &request.server,
        &request.endpoint,
        request.production,
        &request.kind,
    );
    let Ok(Some((id, response))) = handle.update(cx, |_, window, cx| {
        if window.has_active_dialog(cx) {
            return None;
        }
        window.activate_window();
        Some(review.open(window, cx))
    }) else {
        request.busy();
        return;
    };
    let state = cx.global_mut::<State>();
    state.prompting = true;
    let generation = state.generation;
    let revision = state.access_revision;
    cx.spawn(async move |cx| {
        let approved = loop {
            tokio::select! {
                result = response.recv() => break result.ok() == Some(true),
                _ = cx.background_executor().timer(Duration::from_millis(250)) => {
                    if !request.pending() || cx.update(|cx| {
                        let state = cx.global::<State>();
                        state.generation != generation || state.access_revision != revision
                    }) {
                        break false;
                    }
                }
            }
        };
        cx.update(|cx| {
            // Dismiss this exact dialog on client cancellation or expiration.
            let _ = handle.update(cx, |_, window, cx| window.close_dialog_by_id(id, cx));
            let state = cx.global_mut::<State>();
            state.prompting = false;
            request.respond(
                approved && state.generation == generation && state.access_revision == revision,
            );
        });
    })
    .detach();
}

impl KunTerminalApp {
    pub(crate) fn set_mcp(&mut self, enabled: bool, window: &mut Window, cx: &mut Context<Self>) {
        if enabled == cx.global::<State>().enabled {
            return;
        }
        let mut settings = self.config_info.state.settings.clone();
        settings.mcp_enabled = enabled;
        if !enabled {
            // Close the listener even if persisting the preference fails.
            stop(cx);
        }
        if !self.save_preferences(settings, &["mcpEnabled"], cx) {
            window.push_notification(
                error_notification(
                    t(
                        "无法保存 MCP 设置，请检查配置目录权限。",
                        "Could not save MCP settings. Check directory permissions.",
                    ),
                    cx,
                ),
                cx,
            );
            return;
        }
        if enabled {
            start(cx);
        }
    }

    pub(crate) fn set_mcp_policy(
        &mut self,
        policy: McpPolicy,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let state = cx.global::<State>();
        if state.policy == policy {
            return;
        }
        if policy != McpPolicy::Open {
            self.save_mcp_access(
                policy,
                state.allow_all_ssh,
                state.allow_all_commands,
                window,
                cx,
            );
            return;
        }

        let revision = state.access_revision;
        let answer = window.prompt(
            PromptLevel::Warning,
            t("启用放开模式？", "Enable open mode?"),
            Some(t(
                "所有跟随全局的已共享连接将自动批准本机 MCP 客户端执行命令、操作终端和读写文件，包括覆盖文件和传输本机文件。单独设置的模式保持不变。此设置在重启后仍然有效。",
                "Local MCP clients can run commands, use terminals, overwrite files and transfer local files without approval on shared connections that follow the default. Individual modes stay unchanged. This setting persists after restart.",
            )),
            &[t("取消", "Cancel"), t("启用放开模式", "Enable open mode")],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if answer.await.ok() == Some(1) {
                let _ = this.update_in(cx, |app, window, cx| {
                    let state = cx.global::<State>();
                    // A policy or scope change in a second window invalidates
                    // this decision. Never restore a stale selection.
                    if state.access_revision == revision {
                        app.save_mcp_access(
                            policy,
                            state.allow_all_ssh,
                            state.allow_all_commands,
                            window,
                            cx,
                        );
                    }
                });
            }
        })
        .detach();
    }

    pub(crate) fn set_mcp_allow_all_ssh(
        &mut self,
        allow: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let state = cx.global::<State>();
        if state.allow_all_ssh != allow {
            self.save_mcp_access(state.policy, allow, state.allow_all_commands, window, cx);
        }
    }

    pub(crate) fn set_mcp_allow_all_commands(
        &mut self,
        allow: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let state = cx.global::<State>();
        if state.allow_all_commands == allow {
            return;
        }
        if !allow {
            self.save_mcp_access(state.policy, state.allow_all_ssh, false, window, cx);
            return;
        }
        let revision = state.access_revision;
        let answer = window.prompt(
            PromptLevel::Warning,
            t(
                "全部允许快捷命令（含切换用户）？",
                "Allow all quick commands (including switch-user)?",
            ),
            Some(t(
                "所有已保存的普通单行快捷命令和标准「切换用户」命令都将对 MCP 客户端可用。桌面端通过 SSH 无回显输入切换用户密码，不会发送给客户端。在设为「放开」的服务器上，客户端可自动提权并执行命令。",
                "All eligible plain single-line commands and standard switch-user commands will be exposed to MCP clients. KunTerminal enters passwords over SSH with echo disabled and does not share them with clients. On connections set to Open, clients can elevate and execute commands automatically.",
            )),
            &[t("取消", "Cancel"), t("全部允许", "Allow all")],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if answer.await.ok() == Some(1) {
                let _ = this.update_in(cx, |app, window, cx| {
                    let state = cx.global::<State>();
                    if state.access_revision == revision {
                        app.save_mcp_access(state.policy, state.allow_all_ssh, true, window, cx);
                    }
                });
            }
        })
        .detach();
    }

    fn save_mcp_access(
        &mut self,
        policy: McpPolicy,
        allow_all: bool,
        allow_all_commands: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = cx.global::<State>();
        let mut settings = self.config_info.state.settings.clone();
        let mut fields = Vec::new();
        if policy != current.policy {
            settings.mcp_policy = policy;
            fields.push("mcpPolicy");
        }
        if allow_all != current.allow_all_ssh {
            settings.mcp_allow_all_ssh = allow_all;
            fields.push("mcpAllowAllSsh");
        }
        if allow_all_commands != current.allow_all_commands {
            settings.mcp_allow_all_commands = allow_all_commands;
            fields.push("mcpAllowAllCommands");
        }
        if fields.is_empty() {
            return;
        }
        if !self.save_preferences(settings, &fields, cx) {
            window.push_notification(
                error_notification(
                    t(
                        "无法保存 MCP 访问设置。",
                        "Could not save MCP access settings.",
                    ),
                    cx,
                ),
                cx,
            );
            return;
        }
        let saved = &self.config_info.state.settings;
        let state = cx.global_mut::<State>();
        state.policy = saved.mcp_policy;
        state.allow_all_ssh = saved.mcp_allow_all_ssh;
        state.allow_all_commands = saved.mcp_allow_all_commands;
        state.access_revision += 1;
        if let Some(service) = &state.service {
            service.refresh_access();
        }
    }

    pub(crate) fn set_all_mcp_connections(
        &mut self,
        enabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if cx.global::<State>().allow_all_ssh {
            return;
        }
        if let Err(err) = self.config_store.set_all_mcp_connections(enabled) {
            window.push_notification(
                error_notification(
                    format!(
                        "{}{err}",
                        t("无法保存 MCP 授权：", "Could not save MCP access: ")
                    ),
                    cx,
                ),
                cx,
            );
            return;
        }
        // A no-op on disk can still mean our window has stale permissions.
        self.refresh_mcp_connections(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{
        AppContext, Render, ScrollDelta, TestAppContext, base::Root, point, size,
        test::TestWindowExt,
    };

    #[test]
    fn mcp_reviews_separate_requested_data_from_local_decisions() {
        let review = |kind| Review::new("prod", "ops@example.invalid:22", true, &kind);
        let command = "uptime";
        let quick = review(ApprovalKind::Action {
            command: command.into(),
            switch_user: None,
            in_terminal: false,
        });
        assert_eq!(quick.fields[2].1, command);
        assert!(quick.title.contains(t("生产环境", "Production")));
        let quick_sw = review(ApprovalKind::Action {
            command: command.into(),
            switch_user: Some(("Switch deploy".into(), "deploy".into())),
            in_terminal: false,
        });
        assert_eq!(quick_sw.fields[3].1, "Switch deploy (deploy)");
        let exec = |return_output, sensitive| {
            review(ApprovalKind::Exec {
                command: command.into(),
                return_output,
                sensitive,
                switch_user: None,
            })
        };
        let prompt = exec(true, false);
        assert!(
            prompt
                .warning
                .contains(t("当前 SSH 账号", "as the SSH user"))
        );
        let switched = review(ApprovalKind::Exec {
            command: command.into(),
            return_output: true,
            sensitive: false,
            switch_user: Some(("Switch deploy".into(), "deploy".into())),
        });
        assert_eq!(switched.fields[3].1, "Switch deploy (deploy)");
        assert!(
            switched
                .warning
                .contains(t("目标用户", "as the target user"))
        );
        assert!(
            !switched
                .warning
                .contains(t("当前 SSH 账号", "as the SSH user"))
        );
        assert_ne!(prompt.warning, exec(false, false).warning);
        assert_ne!(prompt.warning, exec(true, true).warning);
        assert_eq!(prompt.allow, t("仅执行一次", "Run once"));
        let upload = |overwrite| {
            review(ApprovalKind::Upload {
                local_path: "/tmp/release file".into(),
                remote_path: "/srv/app\u{202e}file\n".into(),
                overwrite,
            })
        };
        let overwrite = upload(true);
        assert_ne!(overwrite.allow, upload(false).allow);
        assert_eq!(overwrite.fields[2].1, "/tmp/release file");
        assert_eq!(overwrite.fields[3].1, r"/srv/app\u{202e}file\u{a}");
        assert_eq!(preview("a\x1b[1mb\rEND", true), r"a\u{1b}[1mb\u{d}END");

        let write = |overwrite| {
            review(ApprovalKind::WriteFile {
                remote_path: "/srv/app\n".into(),
                bytes: 5,
                preview: "a\u{202e}b".into(),
                overwrite,
            })
        };
        assert_ne!(write(false).warning, write(true).warning);
        assert_ne!(write(false).allow, write(true).allow);
        assert_eq!(write(true).fields[2].1, r"/srv/app\u{a}");
        assert_eq!(write(true).fields[3].1, "5");
        assert_eq!(write(true).file_content.as_deref(), Some(r"a\u{202e}b"));
        let read = review(ApprovalKind::ReadFile {
            remote_path: "/srv/app".into(),
            max_bytes: 65536,
        });
        assert_eq!(read.fields[2].1, "/srv/app");
        assert_eq!(read.fields[3].1, "65536");
        let download = |overwrite| {
            review(ApprovalKind::Download {
                remote_path: "/srv/app".into(),
                local_path: "/tmp/app".into(),
                overwrite,
            })
        };
        assert_ne!(download(true).allow, download(false).allow);
        assert_eq!(download(false).fields[3].1, "/tmp/app");
        let journal = review(ApprovalKind::Journal {
            unit: "nginx".into(),
            lines: 20,
        });
        assert_eq!(journal.fields[2].1, "nginx");
        assert_eq!(journal.fields[3].1, "20");
        let terminal = review(ApprovalKind::TerminalOpen { switch_user: None });
        assert_eq!(terminal.allow, t("打开终端", "Open terminal"));
        let switch = review(ApprovalKind::SwitchUser {
            action_name: "Switch deploy".into(),
            target_user: "deploy".into(),
        });
        assert_eq!(switch.allow, t("切换用户", "Switch user"));
        assert_eq!(switch.fields[3].1, "deploy");
        let input = review(ApprovalKind::TerminalInput {
            input: "ls\n".into(),
        });
        assert_eq!(input.fields[2].1, "ls\n");
        assert_eq!(input.allow, t("发送一次", "Send once"));
    }

    #[gpui_kit::test]
    fn mcp_output_dialog_wraps_long_text_and_defaults_to_deny(cx: &mut TestAppContext) {
        struct Host;
        impl Render for Host {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div()
            }
        }
        cx.update(gpui_kit::init);
        let (_, cx) = cx.add_window_view(|window, cx| Root::new(cx.new(|_| Host), window, cx));
        cx.simulate_resize(size(px(530.), px(420.)));
        // Even a full-size one-line file should use a bounded viewport. The
        // bytes at the end must remain available for inspection.
        let content = format!("{}END", "x".repeat(65536 - 3));
        let review = Review::new(
            "demo",
            "ops@example.invalid:22",
            false,
            &ApprovalKind::WriteFile {
                remote_path: "/srv/file.txt".into(),
                bytes: content.len(),
                preview: content.clone(),
                overwrite: true,
            },
        );
        assert_eq!(review.file_content.as_ref(), Some(&content));
        let (id, response) = cx.update(|window, cx| review.open(window, cx));
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.render_frame(cx);
            window.simulate_next_frame(cx);
            window.render_frame(cx);
            assert!(window.find("mcp-file-content").bounds().size.height <= px(200.));
            assert!(window.find("mcp-allow").bounds().bottom() <= px(420.));
            window.click("mcp-deny", cx);
        });
        assert_eq!(response.try_recv(), Ok(false));
        cx.update(|window, cx| window.close_dialog_by_id(id, cx));
        for (event, expected) in [
            ("enter", false),
            ("escape", false),
            ("mcp-deny", false),
            ("mcp-allow", true),
        ] {
            let (id, response) = cx.update(|window, cx| {
                let kind = ApprovalKind::Exec {
                    command: "x".repeat(2048),
                    return_output: true,
                    sensitive: false,
                    switch_user: None,
                };
                Review::new("demo", "ops@example.invalid:22", false, &kind).open(window, cx)
            });
            cx.run_until_parked();
            cx.update(|window, cx| {
                window.render_frame(cx);
                window.simulate_next_frame(cx);
                window.render_frame(cx);
                assert!(window.has_active_dialog(cx));
                assert!(window.find("mcp-value-2").bounds().size.height > px(420.));
                assert!(window.find("mcp-allow").bounds().bottom() <= px(420.));
                window.scroll("mcp-value-0", ScrollDelta::Lines(point(0., -300.)), cx);
                window.render_frame(cx);
                window.simulate_next_frame(cx);
                window.render_frame(cx);
                assert!(
                    window.find("mcp-value-2").bounds().bottom()
                        <= window.find("mcp-allow").bounds().top()
                );
                match event {
                    "enter" | "escape" => window.press(event, cx),
                    id => window.click(id, cx),
                }
            });
            cx.run_until_parked();
            assert_eq!(response.try_recv(), Ok(expected), "{event}");
            cx.update(|window, cx| window.close_dialog_by_id(id, cx));
        }
    }
}
