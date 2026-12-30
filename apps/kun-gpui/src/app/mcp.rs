//! One broker for all windows. Desktop prompts have no counterpart in the MCP API.
use std::time::Duration;

use gpui_kit::{
    Anchor, AnyElement, AnyWindowHandle, App, Context, FontWeight, Global, MouseButton,
    SharedString, WeakEntity, Window,
    assets::IconName,
    base::TestSupportExt,
    component::{
        ActiveTheme, Sizable, WindowExt,
        button::ButtonVariants,
        dialog::{DialogEntrance, DialogId},
        input::{Textarea, TextareaState},
        popover::Popover,
        scroll::ScrollableElement,
    },
    div,
    prelude::*,
    px,
};
use kun_core::mcp::{
    Approval, ApprovalKind, ClientActivity, ClientSnapshot, Event, HttpStatus, McpTransport,
    Service,
};
use kun_proto::{DEFAULT_MCP_HTTP_BIND, DEFAULT_MCP_HTTP_PORT, McpPolicy, Settings};

use super::diagnostics::DiagnosticsTab;
use super::{KunTerminalApp, MainTab, SettingsTab};
use crate::{
    persistence::DesktopRuntime,
    theme::KunTheme,
    views::controls::{
        action_button, compact_button, error_notification, icon_button, notice_notification,
        small_icon_button, toolbar_icon,
    },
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

pub(crate) fn is_client_active(c: &ClientSnapshot) -> bool {
    c.transport == McpTransport::Stdio
        || c.activity == ClientActivity::Active
        || c.status != "Connected"
        || c.progress_pct.is_some()
}

pub(crate) fn format_client_status(c: &ClientSnapshot) -> (String, bool) {
    if let Some(pct) = c.progress_pct {
        return (
            format!(
                "{} ({pct}%)",
                c.progress_label.as_deref().unwrap_or(c.status.as_str())
            ),
            true,
        );
    }
    if c.status != "Connected" {
        let text = if crate::i18n::english() {
            format!("Running · {}", tool_label(&c.status))
        } else {
            format!("执行中 · {}", tool_label(&c.status))
        };
        return (text, true);
    }
    if c.transport == McpTransport::Stdio {
        return (t("在线 · 宿主托管", "Online · Host-managed").to_owned(), true);
    }
    match c.activity {
        ClientActivity::Active => (t("活跃", "Active").to_owned(), true),
        ClientActivity::Idle => {
            if c.idle_secs < 60 {
                (t("空闲 · 刚刚", "Idle · just now").to_owned(), false)
            } else {
                let mins = c.idle_secs / 60;
                let text = if crate::i18n::english() {
                    format!("Idle · {mins}m ago")
                } else {
                    format!("空闲 · {mins} 分钟前")
                };
                (text, false)
            }
        }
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
        "http_auth_guard" => t("HTTP 令牌鉴权拦截", "HTTP token guard"),
        "http_origin_guard" => t("HTTP Origin 拦截", "HTTP origin guard"),
        "http_host_guard" => t("HTTP Host 拦截", "HTTP host guard"),
        _ => t("其他", "Other"),
    }
}

pub(crate) struct PendingApproval {
    pub approval: Approval,
    pub generation: u64,
    pub access_revision: u64,
}

#[derive(Clone)]
struct QueueEntrySummary {
    id: String,
    tool: &'static str,
    server: String,
    production: bool,
    transport: McpTransport,
    remaining_secs: u64,
}

#[derive(Clone)]
struct QueueView {
    active_id: String,
    active_index: usize,
    entries: Vec<QueueEntrySummary>,
}

enum QueueAction {
    Approve,
    Deny,
    DenyAll,
    Minimize,
    Select(String),
}

fn approval_tool_name(kind: &ApprovalKind) -> &'static str {
    match kind {
        ApprovalKind::Action { .. } => "run_action",
        ApprovalKind::Exec { .. } => "exec_command",
        ApprovalKind::Upload { .. } => "upload_file",
        ApprovalKind::ReadFile { .. } => "read_file",
        ApprovalKind::WriteFile { .. } => "write_file",
        ApprovalKind::Download { .. } => "download_file",
        ApprovalKind::Journal { .. } => "check_server",
        ApprovalKind::TerminalOpen { .. } => "open_terminal",
        ApprovalKind::TerminalInput { .. } => "send_terminal_input",
        ApprovalKind::SwitchUser { .. } => "switch_user",
    }
}

pub(crate) fn format_countdown(secs: u64) -> String {
    format!("{:02}:{:02}", secs / 60, secs % 60)
}

pub(crate) fn mask_token(token: &str) -> String {
    if token.len() <= 12 {
        return "••••••••".to_owned();
    }
    let prefix: String = token.chars().take(7).collect();
    let suffix: String = token
        .chars()
        .rev()
        .take(4)
        .collect::<String>()
        .chars()
        .rev()
        .collect();
    format!("{prefix}••••••••••••••••{suffix}")
}

pub(crate) struct State {
    pub enabled: bool,
    pub stdio_enabled: bool,
    pub http_enabled: bool,
    pub http_bind: String,
    pub http_port: u16,
    pub http_origin_strict: bool,
    pub http_allowed_origins: Vec<String>,
    pub progress_enabled: bool,
    pub http_token: String,
    pub http_token_revealed: bool,
    pub http_status: HttpStatus,
    pub allow_all_ssh: bool,
    pub allow_all_commands: bool,
    pub policy: McpPolicy,
    access_revision: u64,
    pub logs_revision: u64,
    pub clients: Vec<ClientSnapshot>,
    pub live_slots: usize,
    pub pending_approvals: Vec<PendingApproval>,
    pub active_approval_id: Option<String>,
    pub approval_minimized: bool,
    pub cfg_mode_http: bool,
    pub cfg_inline_token: bool,
    pub cfg_client_name: String,
    pub service: Option<Service>,
    generation: u64,
    prompting: bool,
    queue_watcher_active: bool,
    dialog_generation: u64,
    active_dialog: Option<(AnyWindowHandle, DialogId)>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            enabled: false,
            stdio_enabled: true,
            http_enabled: false,
            http_bind: DEFAULT_MCP_HTTP_BIND.to_owned(),
            http_port: DEFAULT_MCP_HTTP_PORT,
            http_origin_strict: true,
            http_allowed_origins: Vec::new(),
            progress_enabled: true,
            http_token: String::new(),
            http_token_revealed: false,
            http_status: HttpStatus::Disabled,
            allow_all_ssh: false,
            allow_all_commands: false,
            policy: McpPolicy::default(),
            access_revision: 0,
            logs_revision: 0,
            clients: Vec::new(),
            live_slots: 0,
            pending_approvals: Vec::new(),
            active_approval_id: None,
            approval_minimized: false,
            cfg_mode_http: true,
            cfg_inline_token: false,
            cfg_client_name: String::new(),
            service: None,
            generation: 0,
            prompting: false,
            queue_watcher_active: false,
            dialog_generation: 0,
            active_dialog: None,
        }
    }
}

impl Global for State {}

impl State {
    pub(crate) fn active_clients_count(&self) -> usize {
        self.clients.iter().filter(|c| is_client_active(c)).count()
    }

    pub(crate) fn idle_http_count(&self) -> usize {
        self.clients
            .iter()
            .filter(|c| c.transport == McpTransport::Http && !is_client_active(c))
            .count()
    }

    /// Strictly show the bottom-left sidebar MCP icon only when MCP is enabled
    /// and there is at least one active client or pending approval.
    pub(crate) fn show_sidebar_entry(&self) -> bool {
        self.enabled && (self.active_clients_count() > 0 || !self.pending_approvals.is_empty())
    }

    pub(crate) fn http_endpoint_url(&self) -> String {
        format!("http://{}:{}/mcp", self.http_bind, self.http_port)
    }

    fn sync_settings(&self, settings: &mut Settings) {
        settings.mcp_enabled = self.enabled;
        settings.mcp_stdio_enabled = self.stdio_enabled;
        settings.mcp_http_enabled = self.http_enabled;
        settings.mcp_http_bind = self.http_bind.clone();
        settings.mcp_http_port = self.http_port;
        settings.mcp_http_origin_strict = self.http_origin_strict;
        settings.mcp_http_allowed_origins = self.http_allowed_origins.clone();
        settings.mcp_progress_enabled = self.progress_enabled;
        settings.mcp_allow_all_ssh = self.allow_all_ssh;
        settings.mcp_allow_all_commands = self.allow_all_commands;
        settings.mcp_policy = self.policy;
    }

    fn queue_view(&self) -> Option<QueueView> {
        if self.pending_approvals.is_empty() {
            return None;
        }
        let active_id = self
            .active_approval_id
            .as_ref()
            .filter(|id| self.pending_approvals.iter().any(|p| &p.approval.id == *id))
            .cloned()
            .unwrap_or_else(|| self.pending_approvals[0].approval.id.clone());
        let active_index = self
            .pending_approvals
            .iter()
            .position(|p| p.approval.id == active_id)
            .unwrap_or(0);
        let entries = self
            .pending_approvals
            .iter()
            .map(|p| QueueEntrySummary {
                id: p.approval.id.clone(),
                tool: approval_tool_name(&p.approval.kind),
                server: p.approval.server.clone(),
                production: p.approval.production,
                transport: p.approval.transport,
                remaining_secs: p.approval.remaining().as_secs(),
            })
            .collect();
        Some(QueueView {
            active_id,
            active_index,
            entries,
        })
    }
}

pub(super) fn register_window(settings: &mut Settings, cx: &mut Context<KunTerminalApp>) {
    if !cx.has_global::<State>() {
        let token = cx
            .global::<DesktopRuntime>()
            .config
            .load_or_create_mcp_http_token()
            .unwrap_or_default();
        cx.set_global(State {
            stdio_enabled: settings.mcp_stdio_enabled,
            http_enabled: settings.mcp_http_enabled,
            http_bind: settings.mcp_http_bind.clone(),
            http_port: settings.mcp_http_port,
            http_origin_strict: settings.mcp_http_origin_strict,
            http_allowed_origins: settings.mcp_http_allowed_origins.clone(),
            progress_enabled: settings.mcp_progress_enabled,
            http_token: token,
            allow_all_ssh: settings.mcp_allow_all_ssh,
            allow_all_commands: settings.mcp_allow_all_commands,
            policy: settings.mcp_policy,
            cfg_mode_http: settings.mcp_http_enabled,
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
        state.sync_settings(settings);
        if logs_changed
            && app.current_tab == MainTab::Settings
            && app.settings_tab == SettingsTab::Diagnostics
        {
            app.refresh_call_logs(cx);
        }
        cx.notify();
    })
    .detach();
}

pub(crate) fn on_access_changed(cx: &mut App) {
    if !cx.has_global::<State>() {
        return;
    }
    let config = cx.global::<DesktopRuntime>().config.clone();
    let snapshot = config.load_readonly().state;
    let (close_dialog, should_reopen) = {
        let state = cx.global_mut::<State>();
        if let Some(service) = &state.service {
            service.refresh_access();
            state.live_slots = service.live_slots();
        }
        state.access_revision += 1;
        let new_revision = state.access_revision;
        let mut removed = Vec::new();
        let mut kept = Vec::new();
        for mut item in state.pending_approvals.drain(..) {
            let still_allowed = snapshot.settings.mcp_enabled
                && snapshot.connections.iter().any(|c| {
                    c.id == item.approval.server_id
                        && kun_core::mcp::shared(c, &snapshot.settings)
                });
            if still_allowed && item.approval.pending() {
                // Keep unaffected queued approvals valid; Broker::recheck still
                // verifies the exact per-server grant before execution.
                item.access_revision = new_revision;
                kept.push(item);
            } else {
                removed.push(item);
            }
        }
        state.pending_approvals = kept;
        for item in removed {
            item.approval.reject_with("AUTHORIZATION_CHANGED");
        }
        let close = state.active_dialog.take();
        let reopen = !state.pending_approvals.is_empty() && !state.approval_minimized;
        if state.pending_approvals.is_empty() {
            state.active_approval_id = None;
            state.approval_minimized = false;
            state.prompting = false;
        }
        (close, reopen)
    };
    if let Some((handle, id)) = close_dialog {
        let _ = handle.update(cx, |_, window, cx| window.close_dialog_by_id(id, cx));
    }
    if should_reopen {
        show_approval_dialog(cx);
    }
}

pub(crate) fn stop(cx: &mut App) {
    if !cx.has_global::<State>() {
        return;
    }
    let (close_dialog, pending) = {
        let state = cx.global_mut::<State>();
        state.generation += 1;
        state.clients.clear();
        state.live_slots = 0;
        state.http_status = HttpStatus::Disabled;
        state.enabled = false;
        state.service = None;
        state.prompting = false;
        state.queue_watcher_active = false;
        state.approval_minimized = false;
        state.active_approval_id = None;
        let close = state.active_dialog.take();
        let pending = std::mem::take(&mut state.pending_approvals);
        (close, pending)
    };
    for item in pending {
        item.approval.reject_with("MCP_DISABLED");
    }
    if let Some((handle, id)) = close_dialog {
        let _ = handle.update(cx, |_, window, cx| window.close_dialog_by_id(id, cx));
    }
}

fn push_http_error_toast(bind: &str, port: u16, addr_in_use: bool, cx: &mut App) {
    let Some(handle) = cx
        .active_window()
        .or_else(|| cx.windows().into_iter().next())
    else {
        return;
    };
    let message = if addr_in_use {
        if crate::i18n::english() {
            format!("MCP HTTP port {port} on {bind} is already in use. Switch ports in Settings → MCP server.")
        } else {
            format!("MCP Streamable HTTP 端口 {port}（{bind}）已被占用，请到「设置 → MCP 服务」切换端口。")
        }
    } else if crate::i18n::english() {
        format!("MCP HTTP server failed to start on {bind}:{port}.")
    } else {
        format!("MCP Streamable HTTP 服务无法在 {bind}:{port} 启动。")
    };
    let _ = handle.update(cx, |_, window, cx| {
        window.push_notification(error_notification(message, cx), cx);
    });
}

fn start(cx: &mut App) {
    let config = cx.global::<DesktopRuntime>().config.clone();
    let token = config.load_or_create_mcp_http_token().unwrap_or_default();
    let state = cx.global_mut::<State>();
    state.enabled = true;
    if !token.is_empty() {
        state.http_token = token;
    }
    let Ok((service, events)) = Service::start(config) else {
        return;
    };
    state.http_status = service.http_status();
    state.clients = service.clients_snapshot();
    state.live_slots = service.live_slots();
    state.service = Some(service);
    let generation = state.generation;
    cx.spawn(async move |cx| {
        while let Ok(event) = events.recv().await {
            let active = cx.update(|cx| {
                if cx.global::<State>().generation != generation {
                    return false;
                }
                match event {
                    Event::Clients(clients) => {
                        let state = cx.global_mut::<State>();
                        state.clients = clients;
                        if let Some(svc) = &state.service {
                            state.live_slots = svc.live_slots();
                        }
                    }
                    Event::HttpStatus(status) => {
                        let toast_info = match &status {
                            HttpStatus::Error {
                                bind,
                                port,
                                addr_in_use,
                                ..
                            } => Some((bind.clone(), *port, *addr_in_use)),
                            _ => None,
                        };
                        cx.global_mut::<State>().http_status = status;
                        if let Some((bind, port, addr_in_use)) = toast_info {
                            push_http_error_toast(&bind, port, addr_in_use, cx);
                        }
                    }
                    Event::Confirm(request) => enqueue_approval(request, cx),
                    Event::Record(_) => {
                        let state = cx.global_mut::<State>();
                        state.logs_revision = state.logs_revision.wrapping_add(1);
                        if let Some(svc) = &state.service {
                            state.live_slots = svc.live_slots();
                        }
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

    #[cfg(test)]
    fn open(self, window: &mut Window, cx: &mut App) -> (DialogId, async_channel::Receiver<bool>) {
        let (send, receive) = async_channel::bounded(1);
        let id = self.open_with_callback(
            None,
            std::sync::Arc::new(move |action| {
                let _ = send.try_send(matches!(action, QueueAction::Approve));
            }),
            window,
            cx,
        );
        (id, receive)
    }

    fn open_with_queue(
        self,
        queue: Option<QueueView>,
        window: &mut Window,
        cx: &mut App,
    ) -> (DialogId, async_channel::Receiver<QueueAction>) {
        let (send, receive) = async_channel::bounded(1);
        let id = self.open_with_callback(
            queue,
            std::sync::Arc::new(move |action| {
                let _ = send.try_send(action);
            }),
            window,
            cx,
        );
        (id, receive)
    }

    fn open_with_callback(
        self,
        queue: Option<QueueView>,
        emit: std::sync::Arc<dyn Fn(QueueAction) + Send + Sync>,
        window: &mut Window,
        cx: &mut App,
    ) -> DialogId {
        // Keep large writes in a persistent, scrollable viewport instead of
        // laying out and cloning up to 64 KiB as a new paragraph each frame.
        let content = self.file_content.map(|text| {
            cx.new(|cx| {
                TextareaState::new(window, cx)
                    .soft_wrap(false)
                    .default_value(text)
            })
        });
        let queue_count = queue.as_ref().map(|q| q.entries.len()).unwrap_or(1);
        let title_text = if let Some(q) = &queue
            && q.entries.len() > 1
        {
            format!("{} ({}/{})", self.title, q.active_index + 1, q.entries.len())
        } else {
            self.title.clone()
        };
        let id = window.open_dialog(cx, move |dialog, _, cx| {
            // Dialog's body scrolls independently. Wrap long lines and keep
            // both decisions outside the scroll area, including on small screens.
            let theme = cx.theme();
            let select_tx = emit.clone();
            let mut body = div()
                .w_full()
                .min_w_0()
                .flex_shrink_0()
                .flex()
                .flex_col()
                .gap(px(10.));

            if let Some(q) = &queue
                && q.entries.len() > 1
            {
                let active_id = q.active_id.clone();
                body = body.child(
                    div()
                        .w_full()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(6.))
                        .p(px(8.))
                        .rounded(px(6.))
                        .bg(theme.muted)
                        .children(q.entries.iter().enumerate().map(|(idx, item)| {
                            let is_active = item.id == active_id;
                            let target_id = item.id.clone();
                            let tx = select_tx.clone();
                            let prod_tag = if item.production {
                                t("[生产] ", "[PROD] ")
                            } else {
                                ""
                            };
                            let label = format!(
                                "#{} {}{} · {} · {} ({})",
                                idx + 1,
                                prod_tag,
                                item.tool,
                                preview(&item.server, false),
                                item.transport.as_str(),
                                format_countdown(item.remaining_secs)
                            );
                            let mut btn = compact_button(
                                SharedString::from(format!("mcp-queue-tab-{idx}")),
                                label,
                            );
                            if is_active {
                                btn = btn.primary();
                            }
                            btn.on_click(move |_, _, _| {
                                tx(QueueAction::Select(target_id.clone()));
                            })
                        })),
                );
            }

            body = body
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
            let no = emit.clone();
            let yes = emit.clone();
            let closed = emit.clone();
            let min_tx = emit.clone();
            let deny_all_tx = emit.clone();
            let remaining_label = if let Some(q) = &queue {
                let secs = q
                    .entries
                    .get(q.active_index)
                    .map(|e| e.remaining_secs)
                    .unwrap_or(120);
                if crate::i18n::english() {
                    format!("Expires in {}", format_countdown(secs))
                } else {
                    format!("剩余 {}", format_countdown(secs))
                }
            } else {
                t("2 分钟内有效", "Expires in 2 minutes").to_owned()
            };
            let mut footer = div()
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
                        .child(remaining_label),
                );
            if queue.is_some() {
                footer = footer.child(
                    compact_button("mcp-minimize", t("收起到侧栏", "Minimize")).on_click(
                        move |_, _, _| {
                            min_tx(QueueAction::Minimize);
                        },
                    ),
                );
            }
            if queue_count > 1 {
                footer = footer.child(
                    compact_button("mcp-deny-all", t("全部拒绝", "Deny all")).on_click(
                        move |_, _, _| {
                            deny_all_tx(QueueAction::DenyAll);
                        },
                    ),
                );
            }
            footer = footer
                .child(action_button("mcp-deny", self.deny).primary().on_click(
                    move |_, _, _| {
                        no(QueueAction::Deny);
                    },
                ))
                .child(
                    action_button("mcp-allow", self.allow).on_click(move |_, _, _| {
                        yes(QueueAction::Approve);
                    }),
                );
            // No approval shortcut. Enter on the dialog, Escape, and closing
            // the window cannot authorize anything. Only the allow button can.
            dialog
                .centered()
                .entrance(DialogEntrance::None)
                .w(px(640.))
                .title(title_text.clone())
                .close_button(false)
                .overlay_closable(false)
                .on_ok(|_, _, _| true)
                .on_close(move |_, _, _| {
                    closed(QueueAction::Deny);
                })
                .child(body)
                .footer(footer)
        });
        id
    }
}

fn enqueue_approval(request: Approval, cx: &mut App) {
    if !request.pending() {
        return;
    }
    let has_window = cx
        .active_window()
        .or_else(|| cx.windows().into_iter().next())
        .is_some();
    if !has_window {
        // Fail closed while resident with no approval surface.
        request.reject_with("APPROVAL_UNAVAILABLE");
        return;
    }
    let (should_open, refresh_open) = {
        let state = cx.global_mut::<State>();
        let generation = state.generation;
        let access_revision = state.access_revision;
        let req_id = request.id.clone();
        state.pending_approvals.push(PendingApproval {
            approval: request,
            generation,
            access_revision,
        });
        if state.active_approval_id.is_none() {
            state.active_approval_id = Some(req_id);
        }
        let open = !state.approval_minimized && !state.prompting;
        let refresh = !state.approval_minimized && state.prompting;
        (open, refresh)
    };
    ensure_queue_watcher(cx);
    if should_open || refresh_open {
        show_approval_dialog(cx);
    }
}

fn ensure_queue_watcher(cx: &mut App) {
    let generation = {
        let state = cx.global_mut::<State>();
        if state.queue_watcher_active || state.pending_approvals.is_empty() {
            return;
        }
        state.queue_watcher_active = true;
        state.generation
    };
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            let keep_going = cx.update(|cx| {
                let state = cx.global::<State>();
                if state.generation != generation || state.pending_approvals.is_empty() {
                    cx.global_mut::<State>().queue_watcher_active = false;
                    return false;
                }
                prune_stale_approvals(cx);
                let state = cx.global_mut::<State>();
                if state.pending_approvals.is_empty() {
                    state.queue_watcher_active = false;
                    return false;
                }
                true
            });
            if !keep_going {
                break;
            }
        }
    })
    .detach();
}

fn close_active_dialog(cx: &mut App) {
    let dialog = cx.global_mut::<State>().active_dialog.take();
    if let Some((handle, id)) = dialog {
        let _ = handle.update(cx, |_, window, cx| window.close_dialog_by_id(id, cx));
    }
}

fn prune_stale_approvals(cx: &mut App) -> bool {
    let state = cx.global_mut::<State>();
    let generation = state.generation;
    let before = state.pending_approvals.len();
    state
        .pending_approvals
        .retain(|item| item.generation == generation && item.approval.pending());
    if state.pending_approvals.is_empty() {
        state.active_approval_id = None;
        state.approval_minimized = false;
    } else if !state
        .active_approval_id
        .as_ref()
        .is_some_and(|id| state.pending_approvals.iter().any(|p| &p.approval.id == id))
    {
        state.active_approval_id = Some(state.pending_approvals[0].approval.id.clone());
    }
    state.pending_approvals.len() != before
}

fn show_approval_dialog(cx: &mut App) {
    prune_stale_approvals(cx);
    close_active_dialog(cx);
    let Some(queue_view) = cx.global::<State>().queue_view() else {
        let state = cx.global_mut::<State>();
        state.prompting = false;
        state.queue_watcher_active = false;
        state.approval_minimized = false;
        return;
    };
    let Some(handle) = cx
        .active_window()
        .or_else(|| cx.windows().into_iter().next())
    else {
        return;
    };
    let active_id = queue_view.active_id.clone();
    let review = {
        let state = cx.global::<State>();
        let Some(item) = state
            .pending_approvals
            .iter()
            .find(|p| p.approval.id == active_id)
        else {
            return;
        };
        let mut review = Review::new(
            &item.approval.server,
            &item.approval.endpoint,
            item.approval.production,
            &item.approval.kind,
        );
        let source_label = format!(
            "{} · {}",
            preview(&item.approval.client, false),
            item.approval.transport.as_str()
        );
        review
            .fields
            .insert(2, (t("调用来源", "Client source"), source_label));
        review
    };
    let Ok(Some((dialog_id, response))) = handle.update(cx, |_, window, cx| {
        if window.has_active_dialog(cx) {
            return None;
        }
        window.activate_window();
        Some(review.open_with_queue(Some(queue_view), window, cx))
    }) else {
        // Another modal is currently open; keep queued in sidebar instead of dropping.
        let state = cx.global_mut::<State>();
        state.prompting = false;
        state.approval_minimized = true;
        return;
    };
    let dialog_gen = {
        let state = cx.global_mut::<State>();
        state.dialog_generation = state.dialog_generation.wrapping_add(1);
        state.prompting = true;
        state.approval_minimized = false;
        state.active_approval_id = Some(active_id.clone());
        state.active_dialog = Some((handle, dialog_id));
        state.dialog_generation
    };

    cx.spawn(async move |cx| {
        let action = loop {
            tokio::select! {
                result = response.recv() => break result.ok(),
                _ = cx.background_executor().timer(Duration::from_millis(250)) => {
                    let stale = cx.update(|cx| {
                        let state = cx.global::<State>();
                        if state.dialog_generation != dialog_gen {
                            return true;
                        }
                        let pruned = prune_stale_approvals(cx);
                        let state = cx.global::<State>();
                        pruned
                            || !state
                                .pending_approvals
                                .iter()
                                .any(|p| p.approval.id == active_id && p.approval.pending())
                    });
                    if stale {
                        break None;
                    }
                }
            }
        };
        cx.update(|cx| {
            if cx.global::<State>().dialog_generation != dialog_gen {
                return;
            }
            close_active_dialog(cx);
            let mut reopen = false;
            match action {
                Some(QueueAction::Approve) => {
                    let removed = {
                        let state = cx.global_mut::<State>();
                        let pos = state
                            .pending_approvals
                            .iter()
                            .position(|p| p.approval.id == active_id);
                        pos.map(|idx| state.pending_approvals.remove(idx))
                    };
                    if let Some(item) = removed {
                        let state = cx.global::<State>();
                        let ok = state.generation == item.generation
                            && state.access_revision == item.access_revision;
                        item.approval.respond(ok);
                    }
                    let state = cx.global_mut::<State>();
                    state.prompting = false;
                    reopen = !state.pending_approvals.is_empty();
                }
                Some(QueueAction::Deny) => {
                    let removed = {
                        let state = cx.global_mut::<State>();
                        let pos = state
                            .pending_approvals
                            .iter()
                            .position(|p| p.approval.id == active_id);
                        pos.map(|idx| state.pending_approvals.remove(idx))
                    };
                    if let Some(item) = removed {
                        item.approval.respond(false);
                    }
                    let state = cx.global_mut::<State>();
                    state.prompting = false;
                    reopen = !state.pending_approvals.is_empty();
                }
                Some(QueueAction::DenyAll) => {
                    let all = {
                        let state = cx.global_mut::<State>();
                        state.prompting = false;
                        state.approval_minimized = false;
                        state.active_approval_id = None;
                        std::mem::take(&mut state.pending_approvals)
                    };
                    for item in all {
                        item.approval.respond(false);
                    }
                }
                Some(QueueAction::Minimize) => {
                    let state = cx.global_mut::<State>();
                    state.prompting = false;
                    state.approval_minimized = true;
                }
                Some(QueueAction::Select(next_id)) => {
                    let state = cx.global_mut::<State>();
                    state.prompting = false;
                    state.active_approval_id = Some(next_id);
                    reopen = !state.pending_approvals.is_empty();
                }
                None => {
                    prune_stale_approvals(cx);
                    let state = cx.global_mut::<State>();
                    state.prompting = false;
                    reopen = !state.pending_approvals.is_empty() && !state.approval_minimized;
                }
            }
            if reopen {
                show_approval_dialog(cx);
            }
        });
    })
    .detach();
}

pub(crate) fn render_sidebar_entry(
    theme: &KunTheme,
    app: WeakEntity<KunTerminalApp>,
    cx: &App,
) -> Option<AnyElement> {
    let state = cx.global::<State>();
    if !state.show_sidebar_entry() {
        return None;
    }
    let queue_len = state.pending_approvals.len();
    let clients_len = state.active_clients_count();
    let active_progress = state
        .clients
        .iter()
        .find_map(|c| c.progress_pct.map(|pct| (pct, c.progress_label.clone().unwrap_or_default())));
    let tooltip = if queue_len > 0 {
        if crate::i18n::english() {
            format!("MCP · {queue_len} pending approval(s)")
        } else {
            format!("MCP · {queue_len} 条待审批")
        }
    } else if let Some((pct, _)) = &active_progress {
        if crate::i18n::english() {
            format!("MCP · Transfer {pct}%")
        } else {
            format!("MCP · 传输中 {pct}%")
        }
    } else if crate::i18n::english() {
        format!("MCP · {clients_len} active client(s)")
    } else {
        format!("MCP · {clients_len} 个活跃客户端")
    };

    let trigger_color = theme.accent_text();
    let trigger = toolbar_icon(
        icon_button(
            "sidebar-mcp-btn",
            IconName::Link,
            t("MCP 活跃状态与审批队列", "Active MCP clients & approvals"),
        ),
        theme,
        trigger_color,
    )
    .tooltip(tooltip)
    .with_size(px(22.0))
    .w(px(40.0))
    .h(px(40.0))
    .rounded(px(8.0))
    .when(queue_len > 0, |btn| btn.bg(theme.primary_soft))
    .tooltip_placement(gpui_kit::component::Placement::Right)
    .tooltip_show_delay(Duration::from_millis(140));

    let badge = if queue_len > 0 {
        div()
            .absolute()
            .top(px(2.0))
            .right(px(2.0))
            .min_w(px(16.0))
            .h(px(16.0))
            .px(px(4.0))
            .rounded_full()
            .bg(theme.accent_text())
            .text_size(px(10.0))
            .font_weight(FontWeight::BOLD)
            .text_color(theme.surface)
            .flex()
            .items_center()
            .justify_center()
            .child(queue_len.to_string())
            .into_any_element()
    } else {
        div()
            .absolute()
            .top(px(6.0))
            .right(px(6.0))
            .size(px(7.0))
            .rounded_full()
            .bg(theme.accent_text())
            .into_any_element()
    };

    let pop_theme = theme.clone();
    let popover = Popover::new("sidebar-mcp-popover")
        .appearance(false)
        .anchor(Anchor::BottomLeft)
        .offset(px(8.0))
        .trigger(trigger)
        .content(move |_, _, cx| {
            let popover_entity = cx.entity();
            let state = cx.global::<State>();
            let t_theme = &pop_theme;
            let slots = state.live_slots;
            let idle_count = state.idle_http_count();
            let clients: Vec<(String, String, McpTransport, String, String, bool, bool)> = state
                .clients
                .iter()
                .filter(|c| is_client_active(c))
                .map(|c| {
                    let (status_line, is_active) = format_client_status(c);
                    (
                        c.id.clone(),
                        c.name.clone(),
                        c.transport,
                        c.session.clone(),
                        status_line,
                        is_active,
                        c.can_disconnect,
                    )
                })
                .collect();
            let clients_count = clients.len();
            let queue_items: Vec<(String, &'static str, String, bool, McpTransport, u64)> = state
                .pending_approvals
                .iter()
                .map(|p| {
                    (
                        p.approval.id.clone(),
                        approval_tool_name(&p.approval.kind),
                        p.approval.server.clone(),
                        p.approval.production,
                        p.approval.transport,
                        p.approval.remaining().as_secs(),
                    )
                })
                .collect();

            let mut card = div()
                .id("sidebar-mcp-popover-card")
                .w(px(356.0))
                .p(px(12.0))
                .rounded(px(10.0))
                .bg(t_theme.surface)
                .border_1()
                .border_color(t_theme.line)
                .shadow_lg()
                .flex()
                .flex_col()
                .gap(px(10.0))
                // Keep presses inside the card from bubbling to the popover
                // trigger's root-level `mouse_down` toggle handler.
                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t_theme.text)
                                .child(t("MCP 活跃连接", "Active MCP connections")),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(t_theme.accent_text())
                                .child(if crate::i18n::english() {
                                    if clients_count == 1 {
                                        format!("1 client · SSH {slots}/16")
                                    } else {
                                        format!("{clients_count} clients · SSH {slots}/16")
                                    }
                                } else {
                                    format!("{clients_count} 客户端 · SSH 槽位 {slots}/16")
                                }),
                        ),
                );

            if !clients.is_empty() {
                let mut list = div()
                    .id("mcp-pop-clients")
                    .test_support()
                    .max_h(px(210.0))
                    .overflow_y_scrollbar()
                    .flex()
                    .flex_col()
                    .gap(px(6.0));
                for (idx, (cid, name, transport, session, status_line, is_active, can_disconnect)) in
                    clients.into_iter().enumerate()
                {
                    let transport_label = match transport {
                        McpTransport::Http => "HTTP",
                        McpTransport::Stdio => "stdio",
                    };
                    let mut row = div()
                        .p(px(8.0))
                        .rounded(px(7.0))
                        .bg(t_theme.canvas)
                        .border_1()
                        .border_color(t_theme.line_soft)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(3.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .min_w_0()
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .size(px(6.0))
                                                .rounded_full()
                                                .bg(if is_active {
                                                    t_theme.accent_text()
                                                } else {
                                                    t_theme.muted
                                                }),
                                        )
                                        .child(
                                            div()
                                                .min_w_0()
                                                .truncate()
                                                .text_size(px(12.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(t_theme.text)
                                                .child(preview(&name, false)),
                                        )
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .px(px(4.5))
                                                .py(px(1.0))
                                                .rounded(px(4.0))
                                                .bg(t_theme.primary_soft)
                                                .text_size(px(10.0))
                                                .text_color(t_theme.accent_text())
                                                .child(transport_label),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(4.0))
                                        .min_w_0()
                                        .pl(px(12.0))
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .font_family("JetBrains Mono")
                                                .text_size(px(10.5))
                                                .text_color(t_theme.secondary_text())
                                                .child(session),
                                        )
                                        .child(
                                            div()
                                                .min_w_0()
                                                .truncate()
                                                .text_size(px(10.5))
                                                .text_color(t_theme.secondary_text())
                                                .child(format!("· {status_line}")),
                                        ),
                                ),
                        );
                    if can_disconnect {
                        let kick_app = app.clone();
                        let disconnect_tip = match transport {
                            McpTransport::Http => t("断开此 HTTP 会话", "Disconnect HTTP session"),
                            McpTransport::Stdio => t("断开此 stdio 客户端", "Disconnect stdio client"),
                        };
                        row = row.child(
                            small_icon_button(
                                SharedString::from(format!("mcp-pop-kick-{idx}")),
                                IconName::Unlink,
                                disconnect_tip,
                            )
                            .text_color(t_theme.secondary_text())
                            .tint(t_theme.danger_soft, t_theme.error_text())
                            .on_click(move |_, _, cx| {
                                let _ = kick_app.update(cx, |app, cx| {
                                    app.disconnect_mcp_client(cid.clone(), cx);
                                });
                            }),
                        );
                    }
                    list = list.child(row);
                }
                card = card.child(list);
            }

            if idle_count > 0 {
                let clear_app = app.clone();
                card = card.child(
                    div()
                        .px(px(8.0))
                        .py(px(5.0))
                        .rounded(px(6.0))
                        .bg(t_theme.canvas)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(t_theme.secondary_text())
                                .child(if crate::i18n::english() {
                                    format!("{idle_count} idle HTTP session(s)")
                                } else {
                                    format!("另有 {idle_count} 个空闲 HTTP 会话")
                                }),
                        )
                        .child(
                            compact_button("mcp-pop-clear-idle", t("清理", "Clear")).on_click(
                                move |_, _, cx| {
                                    let _ = clear_app.update(cx, |app, cx| {
                                        app.disconnect_idle_mcp_clients(cx);
                                    });
                                },
                            ),
                        ),
                );
            }

            if !queue_items.is_empty() {
                let mut q_box = div()
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t_theme.warning_text())
                            .child(if crate::i18n::english() {
                                format!("Pending approvals ({})", queue_items.len())
                            } else {
                                format!("待审批队列（{}）", queue_items.len())
                            }),
                    );
                for (idx, (id, tool, server, prod, transport, rem)) in
                    queue_items.into_iter().enumerate()
                {
                    let open_app = app.clone();
                    q_box = q_box.child(
                        div()
                            .id(SharedString::from(format!("mcp-pop-q-{idx}")))
                            .p(px(7.0))
                            .rounded(px(6.0))
                            .bg(t_theme.canvas)
                            .border_1()
                            .border_color(t_theme.line_soft)
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .on_click(move |_, window, cx| {
                                let _ = open_app.update(cx, |app, cx| {
                                    app.open_mcp_approval_queue(Some(id.clone()), window, cx);
                                });
                            })
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(if prod {
                                                t_theme.error_text()
                                            } else {
                                                t_theme.text
                                            })
                                            .child(format!("#{} {}", idx + 1, tool)),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .text_color(t_theme.secondary_text())
                                            .child(format!(
                                                "{} · {}",
                                                preview(&server, false),
                                                transport.as_str()
                                            )),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .font_family("JetBrains Mono")
                                    .text_color(t_theme.warning_text())
                                    .child(format_countdown(rem)),
                            ),
                    );
                }
                card = card.child(q_box);
            }

            let settings_app = app.clone();
            let logs_app = app.clone();
            let settings_popover = popover_entity.clone();
            let logs_popover = popover_entity;
            card.child(
                div()
                    .pt(px(6.0))
                    .border_t_1()
                    .border_color(t_theme.line_soft)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        compact_button(
                            "mcp-pop-settings",
                            t("MCP 服务设置", "MCP settings"),
                        )
                        .on_click(move |_, window, cx| {
                            let _ = settings_app
                                .update(cx, |app, cx| app.open_mcp_settings(window, cx));
                            let _ = settings_popover.update(cx, |state, cx| {
                                state.dismiss(window, cx);
                            });
                        }),
                    )
                    .child(
                        compact_button("mcp-pop-logs", t("调用日志", "Call logs"))
                            .icon(IconName::ArrowRight)
                            .on_click(move |_, window, cx| {
                                let _ = logs_app.update(cx, |app, cx| {
                                    app.open_diagnostics_tab(DiagnosticsTab::McpLogs, window, cx);
                                });
                                let _ = logs_popover.update(cx, |state, cx| {
                                    state.dismiss(window, cx);
                                });
                            }),
                    ),
            )
        });

    Some(
        div()
            .relative()
            .child(popover)
            .child(badge)
            .into_any_element(),
    )
}

impl KunTerminalApp {
    pub(crate) fn open_mcp_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings_tab = SettingsTab::Mcp;
        self.switch_tab(MainTab::Settings, window, cx);
    }

    pub(crate) fn open_mcp_approval_queue(
        &mut self,
        approval_id: Option<String>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        {
            let state = cx.global_mut::<State>();
            if let Some(id) = approval_id {
                state.active_approval_id = Some(id);
            }
            state.approval_minimized = false;
        }
        show_approval_dialog(cx);
    }

    pub(crate) fn set_mcp_stdio(
        &mut self,
        enabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if enabled == cx.global::<State>().stdio_enabled {
            return;
        }
        let mut settings = self.config_info.state.settings.clone();
        settings.mcp_stdio_enabled = enabled;
        if !self.save_preferences(settings, &["mcpStdioEnabled"], cx) {
            window.push_notification(
                error_notification(
                    t("无法保存 MCP 设置。", "Could not save MCP settings."),
                    cx,
                ),
                cx,
            );
            return;
        }
        cx.global_mut::<State>().stdio_enabled = enabled;
    }

    pub(crate) fn set_mcp_http(
        &mut self,
        enabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if enabled == cx.global::<State>().http_enabled {
            return;
        }
        let mut settings = self.config_info.state.settings.clone();
        settings.mcp_http_enabled = enabled;
        if !self.save_preferences(settings, &["mcpHttpEnabled"], cx) {
            window.push_notification(
                error_notification(
                    t("无法保存 MCP HTTP 设置。", "Could not save MCP HTTP settings."),
                    cx,
                ),
                cx,
            );
            return;
        }
        let token = self
            .config_store
            .load_or_create_mcp_http_token()
            .unwrap_or_default();
        let state = cx.global_mut::<State>();
        state.http_enabled = enabled;
        if !token.is_empty() {
            state.http_token = token;
        }
        if enabled {
            state.cfg_mode_http = true;
        }
        if let Some(service) = &state.service {
            service.reload_http();
        }
    }

    pub(crate) fn set_mcp_http_bind(
        &mut self,
        bind: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let normalized = if bind == "0.0.0.0" {
            "0.0.0.0"
        } else {
            DEFAULT_MCP_HTTP_BIND
        };
        if cx.global::<State>().http_bind == normalized {
            return;
        }
        let mut settings = self.config_info.state.settings.clone();
        settings.mcp_http_bind = normalized.to_owned();
        if !self.save_preferences(settings, &["mcpHttpBind"], cx) {
            window.push_notification(
                error_notification(
                    t("无法保存监听地址。", "Could not save bind address."),
                    cx,
                ),
                cx,
            );
            return;
        }
        let state = cx.global_mut::<State>();
        state.http_bind = normalized.to_owned();
        if let Some(service) = &state.service {
            service.reload_http();
        }
    }

    pub(crate) fn set_mcp_http_port(
        &mut self,
        port: u16,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if port < 1024 {
            return;
        }
        if cx.global::<State>().http_port == port
            && !matches!(cx.global::<State>().http_status, HttpStatus::Error { .. })
        {
            return;
        }
        let mut settings = self.config_info.state.settings.clone();
        settings.mcp_http_port = port;
        if !self.save_preferences(settings, &["mcpHttpPort"], cx) {
            window.push_notification(
                error_notification(
                    t("无法保存监听端口。", "Could not save HTTP port."),
                    cx,
                ),
                cx,
            );
            return;
        }
        self.preferences
            .mcp_http_port
            .update(cx, |input, cx| input.set_value(port.to_string(), window, cx));
        let state = cx.global_mut::<State>();
        state.http_port = port;
        if let Some(service) = &state.service {
            service.reload_http();
        }
    }

    pub(crate) fn set_mcp_http_origin_strict(
        &mut self,
        strict: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if cx.global::<State>().http_origin_strict == strict {
            return;
        }
        let mut settings = self.config_info.state.settings.clone();
        settings.mcp_http_origin_strict = strict;
        if !self.save_preferences(settings, &["mcpHttpOriginStrict"], cx) {
            window.push_notification(
                error_notification(
                    t("无法保存 Origin 校验设置。", "Could not save Origin setting."),
                    cx,
                ),
                cx,
            );
            return;
        }
        let state = cx.global_mut::<State>();
        state.http_origin_strict = strict;
        if let Some(service) = &state.service {
            service.reload_http();
        }
    }

    pub(crate) fn add_mcp_http_origin(
        &mut self,
        raw: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let trimmed = raw.trim().trim_end_matches('/');
        if trimmed.is_empty()
            || trimmed.len() > 256
            || !(trimmed.starts_with("http://") || trimmed.starts_with("https://"))
            || trimmed.chars().any(char::is_whitespace)
        {
            window.push_notification(
                error_notification(
                    t(
                        "请输入合法的 Origin（如 http://localhost:3000）。",
                        "Enter a valid Origin (e.g. http://localhost:3000).",
                    ),
                    cx,
                ),
                cx,
            );
            return false;
        }
        let mut origins = cx.global::<State>().http_allowed_origins.clone();
        if origins.iter().any(|o| o.eq_ignore_ascii_case(trimmed)) {
            return true;
        }
        origins.push(trimmed.to_owned());
        let mut settings = self.config_info.state.settings.clone();
        settings.mcp_http_allowed_origins = origins;
        if !self.save_preferences(settings, &["mcpHttpAllowedOrigins"], cx) {
            return false;
        }
        let saved = self.config_info.state.settings.mcp_http_allowed_origins.clone();
        let state = cx.global_mut::<State>();
        state.http_allowed_origins = saved;
        if let Some(service) = &state.service {
            service.reload_http();
        }
        true
    }

    pub(crate) fn remove_mcp_http_origin(
        &mut self,
        origin: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut origins = cx.global::<State>().http_allowed_origins.clone();
        origins.retain(|o| !o.eq_ignore_ascii_case(origin));
        let mut settings = self.config_info.state.settings.clone();
        settings.mcp_http_allowed_origins = origins;
        if !self.save_preferences(settings, &["mcpHttpAllowedOrigins"], cx) {
            return;
        }
        let saved = self.config_info.state.settings.mcp_http_allowed_origins.clone();
        let state = cx.global_mut::<State>();
        state.http_allowed_origins = saved;
        if let Some(service) = &state.service {
            service.reload_http();
        }
    }

    pub(crate) fn set_mcp_progress_enabled(
        &mut self,
        enabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if cx.global::<State>().progress_enabled == enabled {
            return;
        }
        let mut settings = self.config_info.state.settings.clone();
        settings.mcp_progress_enabled = enabled;
        if !self.save_preferences(settings, &["mcpProgressEnabled"], cx) {
            window.push_notification(
                error_notification(
                    t("无法保存进度通知设置。", "Could not save progress setting."),
                    cx,
                ),
                cx,
            );
            return;
        }
        let state = cx.global_mut::<State>();
        state.progress_enabled = enabled;
        if let Some(service) = &state.service {
            service.reload_http();
        }
    }

    pub(crate) fn rotate_mcp_http_token(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rotated = if let Some(service) = cx.global::<State>().service.as_ref() {
            service.rotate_http_token()
        } else {
            self.config_store.rotate_mcp_http_token()
        };
        match rotated {
            Ok(token) => {
                cx.global_mut::<State>().http_token = token;
                window.push_notification(
                    notice_notification(
                        t(
                            "已轮换 Bearer Token，旧 HTTP 会话已失效。",
                            "Bearer token rotated. Previous HTTP sessions have been invalidated.",
                        ),
                        cx,
                    ),
                    cx,
                );
            }
            Err(_) => {
                window.push_notification(
                    error_notification(
                        t("轮换 Bearer Token 失败。", "Failed to rotate Bearer token."),
                        cx,
                    ),
                    cx,
                );
            }
        }
    }

    pub(crate) fn disconnect_mcp_client(&mut self, client_id: String, cx: &mut Context<Self>) {
        if let Some(service) = cx.global::<State>().service.as_ref() {
            service.disconnect_client(&client_id);
        }
    }

    pub(crate) fn disconnect_idle_mcp_clients(&mut self, cx: &mut Context<Self>) {
        if let Some(service) = cx.global::<State>().service.as_ref() {
            service.disconnect_idle_http_clients();
        }
    }

    pub(crate) fn toggle_mcp_token_revealed(&mut self, cx: &mut Context<Self>) {
        let state = cx.global_mut::<State>();
        state.http_token_revealed = !state.http_token_revealed;
    }

    pub(crate) fn set_mcp_cfg_mode_http(&mut self, http: bool, cx: &mut Context<Self>) {
        cx.global_mut::<State>().cfg_mode_http = http;
    }

    pub(crate) fn set_mcp_cfg_inline_token(&mut self, inline: bool, cx: &mut Context<Self>) {
        cx.global_mut::<State>().cfg_inline_token = inline;
    }

    pub(crate) fn set_mcp_cfg_client_name(&mut self, name: String, cx: &mut Context<Self>) {
        let state = cx.global_mut::<State>();
        if state.cfg_client_name != name {
            state.cfg_client_name = name;
        }
    }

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
        let answer = crate::views::confirm::Confirm::new(
            gpui_kit::assets::IconName::ShieldAlert,
            t("启用放开模式？", "Enable open mode?"),
            t(
                "以下权限适用于跟随全局设置的共享连接，单独设置的模式不变。",
                "Applies to shared connections that use the global policy. Individual settings stay unchanged.",
            ),
            t("启用放开模式", "Enable open mode"),
        )
        .panel(t(
            "• 执行命令、操作终端\n• 读取、写入和覆盖文件\n• 传输本地和远程文件",
            "• Run commands and control terminals\n• Read, write and overwrite files\n• Transfer local and remote files",
        ))
        .warning(t(
            "本机 MCP 客户端无需再次确认即可执行这些操作。此设置在重启后仍然有效。",
            "Local MCP clients can do this without further approval, even after restart.",
        ))
        .danger()
        .open(window, cx);
        cx.spawn_in(window, async move |this, cx| {
            if answer.await.ok() == Some(true) {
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
        let answer = crate::views::confirm::Confirm::new(
            gpui_kit::assets::IconName::ShieldAlert,
            t(
                "全部允许快捷命令（含切换用户）？",
                "Allow all quick commands (including switch-user)?",
            ),
            t(
                "MCP 客户端将可调用所有已保存的普通单行快捷命令和标准切换用户命令。",
                "MCP clients will have access to all eligible single-line and standard switch-user commands.",
            ),
            t("全部允许", "Allow all"),
        )
        .panel(t(
            "切换用户密码通过 SSH 无回显输入，不会发送给客户端。",
            "KunTerminal enters passwords over SSH with echo disabled and never sends them to clients.",
        ))
        .warning(t(
            "在放开模式下，客户端可以自动提权并执行命令。",
            "In Open mode, clients can elevate privileges and run commands automatically.",
        ))
        .danger()
        .open(window, cx);
        cx.spawn_in(window, async move |this, cx| {
            if answer.await.ok() == Some(true) {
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
        {
            let state = cx.global_mut::<State>();
            state.policy = saved.mcp_policy;
            state.allow_all_ssh = saved.mcp_allow_all_ssh;
            state.allow_all_commands = saved.mcp_allow_all_commands;
        }
        on_access_changed(cx);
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

    #[gpui_kit::test]
    fn mcp_popover_footer_buttons_navigate_then_close_popover(cx: &mut TestAppContext) {
        use std::cell::Cell;
        use std::rc::Rc;

        use gpui_kit::{IntoElement, Render};

        struct PopoverHarness {
            navigations: Rc<Cell<u32>>,
        }
        impl Render for PopoverHarness {
            fn render(
                &mut self,
                _: &mut Window,
                _: &mut Context<Self>,
            ) -> impl IntoElement {
                let navigations = self.navigations.clone();
                let trigger = gpui_kit::component::button::Button::new("sidebar-mcp-btn")
                    .label("MCP");
                Popover::new("sidebar-mcp-popover")
                    .appearance(false)
                    .anchor(Anchor::BottomLeft)
                    .trigger(trigger)
                    .content(move |_, _, cx| {
                        let popover_entity = cx.entity();
                        let settings_popover = popover_entity.clone();
                        let logs_popover = popover_entity;
                        let settings_nav = navigations.clone();
                        let logs_nav = navigations.clone();
                        div()
                            .id("sidebar-mcp-popover-card")
                            .w(px(356.0))
                            .p(px(12.0))
                            .flex()
                            .flex_col()
                            .gap(px(10.0))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation();
                            })
                            .child(
                                compact_button("mcp-pop-settings", "MCP 服务设置").on_click(
                                    move |_, window, cx| {
                                        settings_nav.set(settings_nav.get() + 1);
                                        let _ = settings_popover
                                            .update(cx, |state, cx| state.dismiss(window, cx));
                                    },
                                ),
                            )
                            .child(
                                compact_button("mcp-pop-logs", "调用日志").on_click(
                                    move |_, window, cx| {
                                        logs_nav.set(logs_nav.get() + 10);
                                        let _ = logs_popover
                                            .update(cx, |state, cx| state.dismiss(window, cx));
                                    },
                                ),
                            )
                    })
            }
        }

        cx.update(|cx| {
            gpui_kit::init(cx);
        });
        let navigations = Rc::new(Cell::new(0));
        let (_, cx) = cx.add_window_view({
            let navigations = navigations.clone();
            move |window, cx| {
                let view = cx.new(|_| PopoverHarness { navigations });
                Root::new(view, window, cx)
            }
        });

        // Open popover, click "MCP 服务设置": handler runs once and popover closes.
        cx.update(|window, cx| {
            window.render_frame(cx);
            window.click("sidebar-mcp-btn", cx);
            window.render_frame(cx);
            assert!(window.try_find("mcp-pop-settings").is_some());
            window.click("mcp-pop-settings", cx);
            window.render_frame(cx);
            assert!(window.try_find("mcp-pop-settings").is_none());
        });
        assert_eq!(navigations.get(), 1);

        // Reopen popover, click "调用日志": handler runs once and popover closes.
        cx.update(|window, cx| {
            window.click("sidebar-mcp-btn", cx);
            window.render_frame(cx);
            assert!(window.try_find("mcp-pop-logs").is_some());
            window.click("mcp-pop-logs", cx);
            window.render_frame(cx);
            assert!(window.try_find("mcp-pop-logs").is_none());
        });
        assert_eq!(navigations.get(), 11);
    }
}
