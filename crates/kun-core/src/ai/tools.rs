//! Shared DevOps AI tool definitions, policy evaluation, background SSH/SFTP
//! execution with autonomous switch-user escalation, and hybrid CJK/ASCII
//! knowledge matching.
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::config::{ConfigLoadResult, ConfigStore, SavedSshRoute};
use crate::ssh::mcp::{self as ssh_mcp, CheckRequest, Journal, Operation, Preview};
use crate::switch_user;

mod files;
mod inspection;
mod task_grant;
pub use inspection::is_diagnostic_script;
pub use task_grant::TaskGrant;
pub use files::{
    AiFilePreview, AiFileRollback, AiRollbackPreview, start_apply_file_rollback,
    start_file_rollback_preview, start_read_file_preview, validate_ai_file_path,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiExecutionChannel {
    BackgroundSsh,
    ForegroundPty,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiPolicyMode {
    ReadOnly,
    Strict,
    Standard,
    Open,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SwitchActionInfo {
    pub id: String,
    pub name: String,
    pub target_user: String,
    pub strategy_display: String,
    pub is_default: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "tool", rename_all = "snake_case")]
pub enum AiToolCall {
    ExecCommand {
        command: String,
        #[serde(default)]
        switch_action_id: Option<String>,
        #[serde(default)]
        reason: String,
    },
    ReadFile {
        #[serde(default)]
        switch_action_id: Option<String>,
        remote_path: String,
        #[serde(default)]
        max_bytes: Option<usize>,
        #[serde(default)]
        reason: String,
    },
    WriteFile {
        #[serde(default)]
        switch_action_id: Option<String>,
        remote_path: String,
        content: String,
        #[serde(default = "default_true")]
        overwrite: bool,
        #[serde(default = "default_true")]
        backup: bool,
        #[serde(default)]
        reason: String,
    },
    ListFiles {
        #[serde(default)]
        switch_action_id: Option<String>,
        path: String,
        #[serde(default)]
        reason: String,
    },
    CheckServer {
        #[serde(default)]
        services: Vec<String>,
        #[serde(default)]
        mounts: Vec<String>,
        #[serde(default)]
        top_processes: Option<u8>,
        #[serde(default)]
        journal_unit: Option<String>,
        #[serde(default)]
        journal_lines: Option<u16>,
        #[serde(default)]
        reason: String,
    },
    ProposeMemory {
        note: String,
    },
}

fn default_true() -> bool {
    true
}

impl AiToolCall {
    pub fn name(&self) -> &'static str {
        match self {
            Self::ExecCommand { .. } => "exec_command",
            Self::ReadFile { .. } => "read_file",
            Self::WriteFile { .. } => "write_file",
            Self::ListFiles { .. } => "list_files",
            Self::CheckServer { .. } => "check_server",
            Self::ProposeMemory { .. } => "propose_memory",
        }
    }

    pub fn summary(&self) -> String {
        match self {
            Self::ExecCommand { command, .. } => command.clone(),
            Self::ReadFile { remote_path, .. } => format!("read_file {remote_path}"),
            Self::WriteFile { remote_path, .. } => format!("write_file {remote_path}"),
            Self::ListFiles { path, .. } => format!("list_files {path}"),
            Self::CheckServer { .. } => "check_server".to_owned(),
            Self::ProposeMemory { note } => note.clone(),
        }
    }

    pub fn display_title(&self) -> String {
        let reason = self.reason().trim();
        if !reason.is_empty() && !matches!(self, Self::ProposeMemory { .. }) {
            return reason.to_owned();
        }
        match self {
            Self::CheckServer { .. } => "结构化健康体检".to_owned(),
            Self::ReadFile { remote_path, .. } => {
                let name = Path::new(remote_path)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or(remote_path.as_str());
                format!("读取文件 {name}")
            }
            Self::WriteFile { remote_path, .. } => {
                let name = Path::new(remote_path)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or(remote_path.as_str());
                format!("写入文件 {name}")
            }
            Self::ListFiles { path, .. } => format!("列出目录 {path}"),
            Self::ExecCommand { command, .. } => {
                let first_line = command.lines().next().unwrap_or(command.as_str()).trim();
                let compact: String = first_line.chars().take(52).collect();
                if first_line.chars().count() > 52 {
                    format!("{compact}…")
                } else {
                    compact
                }
            }
            Self::ProposeMemory { note } => note.clone(),
        }
    }

    pub fn reason(&self) -> &str {
        match self {
            Self::ExecCommand { reason, .. }
            | Self::ReadFile { reason, .. }
            | Self::WriteFile { reason, .. }
            | Self::ListFiles { reason, .. }
            | Self::CheckServer { reason, .. } => reason.as_str(),
            Self::ProposeMemory { note } => note.as_str(),
        }
    }

    pub fn switch_action_id(&self) -> Option<&str> {
        match self {
            Self::ExecCommand {
                switch_action_id, ..
            }
            | Self::ReadFile {
                switch_action_id, ..
            }
            | Self::WriteFile {
                switch_action_id, ..
            }
            | Self::ListFiles {
                switch_action_id, ..
            } => switch_action_id.as_deref().filter(|s| !s.trim().is_empty()),
            _ => None,
        }
    }

    pub fn is_file_tool(&self) -> bool {
        matches!(
            self,
            Self::ReadFile { .. } | Self::WriteFile { .. } | Self::ListFiles { .. }
        )
    }

    pub fn set_file_switch_action_id(&mut self, id: Option<String>) {
        match self {
            Self::ReadFile {
                switch_action_id, ..
            }
            | Self::WriteFile {
                switch_action_id, ..
            }
            | Self::ListFiles {
                switch_action_id, ..
            } => *switch_action_id = id,
            _ => {}
        }
    }

    pub fn is_read_only(&self) -> bool {
        match self {
            Self::ReadFile { .. } | Self::ListFiles { .. } | Self::CheckServer { .. } => true,
            Self::ExecCommand { command, .. } => inspection::is_read_only(command),
            Self::WriteFile { .. } | Self::ProposeMemory { .. } => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToolApprovalDecision {
    AutoApprove,
    NeedsConfirmation {
        risky: bool,
        elevated: bool,
        production: bool,
        can_session_allow_ro_priv: bool,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AiToolResult {
    pub tool: String,
    pub success: bool,
    pub exit_code: Option<i32>,
    pub output: String,
    pub switched_user: Option<String>,
    pub backup_path: Option<String>,
    /// Only the desktop that observed the successful write may offer a restore.
    #[serde(skip)]
    pub rollback: Option<AiFileRollback>,
    pub duration_ms: u64,
}

#[derive(Clone, Copy, Debug)]
pub struct BuiltinSkill {
    pub id: &'static str,
    pub slash: &'static str,
    pub name: &'static str,
    pub permission_hint: &'static str,
    pub description: &'static str,
    pub instructions: &'static str,
}

pub const BUILTIN_SKILLS: &[BuiltinSkill] = &[
    BuiltinSkill {
        id: "nginx-502",
        slash: "/nginx502",
        name: "Nginx 502 排查",
        permission_hint: "允许只读提权",
        description: "检查 upstream、端口监听与错误日志，定位 502 根因并给出配置 Diff。",
        instructions: "Diagnose Nginx 502 Bad Gateway: first inspect nginx status and listening ports with read-only commands; if error.log requires elevated privileges, request exec_command with an available switch_action_id; before modifying config, inspect existing file and propose minimal changes.",
    },
    BuiltinSkill {
        id: "disk-full",
        slash: "/disk",
        name: "磁盘空间排查",
        permission_hint: "纯只读",
        description: "定位磁盘爆满目录、大日志文件及已删除未释放句柄。",
        instructions: "Investigate disk usage using read-only commands (df -h, df -i, du, lsof +L1). Never delete files automatically; summarize candidate directories and safe cleanup steps.",
    },
    BuiltinSkill {
        id: "java-startup-failed",
        slash: "/java",
        name: "Java 启动排查",
        permission_hint: "纯只读",
        description: "排查 JVM 进程退出、OOM、端口冲突与启动日志。",
        instructions: "Diagnose Java application startup failures, JVM memory flags, GC/OOM logs, and port conflicts using read-only inspection first.",
    },
    BuiltinSkill {
        id: "port-conflict",
        slash: "/port",
        name: "端口冲突排查",
        permission_hint: "纯只读",
        description: "定位占用目标监听端口的进程与服务归属。",
        instructions: "Identify which process and service owns the conflicting local listening port using read-only commands.",
    },
    BuiltinSkill {
        id: "mysql-connect-failed",
        slash: "/mysql",
        name: "MySQL 连接排查",
        permission_hint: "纯只读",
        description: "检查数据库服务状态、监听地址、连接数与错误日志。",
        instructions: "Check database service health, listening endpoint, error logs, and connectivity via read-only commands.",
    },
    BuiltinSkill {
        id: "docker-container-abnormal",
        slash: "/docker",
        name: "容器状态排查",
        permission_hint: "纯只读",
        description: "检查容器重启原因、ExitCode、资源占用与最近日志。",
        instructions: "Inspect container state, exit codes (e.g. OOM 137), resource limits, and recent logs via read-only commands.",
    },
    BuiltinSkill {
        id: "logs",
        slash: "/logs",
        name: "日志诊断",
        permission_hint: "允许只读提权",
        description: "分析近期错误日志、高频异常与可能根因。",
        instructions: "Analyze recent logs, identify recurring errors and stack traces, and explain likely root causes.",
    },
    BuiltinSkill {
        id: "system",
        slash: "/health",
        name: "一键主机体检",
        permission_hint: "纯只读",
        description: "全面检查 CPU、内存、磁盘、负载与关键服务状态。",
        instructions: "Run a quick read-only system health check (check_server or uptime/free/df/ps) and summarize bottlenecks.",
    },
];

pub fn dangerous_command(command: &str) -> bool {
    let lower = command.to_ascii_lowercase();
    [
        "rm -rf",
        "rm -fr",
        "mkfs",
        "dd if=",
        "shutdown",
        "reboot",
        "poweroff",
        "halt",
        "init 0",
        "init 6",
        "iptables -f",
        "iptables --flush",
        "chmod -r 777",
        "chown -r",
        "> /dev/sd",
        "drop database",
        "drop table",
        "truncate table",
    ]
    .iter()
    .any(|pattern| lower.contains(pattern))
}

/// Evaluate whether an AI tool invocation can auto-run or requires inline approval.
pub fn evaluate_tool_policy(
    call: &AiToolCall,
    mode: AiPolicyMode,
    production: bool,
    session_allow_ro_priv: bool,
) -> ToolApprovalDecision {
    if matches!(call, AiToolCall::ProposeMemory { .. }) {
        return ToolApprovalDecision::NeedsConfirmation {
            risky: false,
            elevated: false,
            production,
            can_session_allow_ro_priv: false,
        };
    }
    let elevated = call.switch_action_id().is_some();
    // Sensitive file sources require review just like the equivalent shell
    // read. A per-turn grant for reading logs must not cover credentials.
    let read_only = call.is_read_only()
        && !matches!(call, AiToolCall::ReadFile {remote_path,..} if inspection::sensitive_source(remote_path));
    let risky = match call {
        AiToolCall::ExecCommand { command, .. } => dangerous_command(command),
        AiToolCall::WriteFile { .. } => true,
        _ => false,
    };

    if risky {
        return ToolApprovalDecision::NeedsConfirmation {
            risky: true,
            elevated,
            production,
            can_session_allow_ro_priv: false,
        };
    }

    match mode {
        AiPolicyMode::ReadOnly | AiPolicyMode::Strict => ToolApprovalDecision::NeedsConfirmation {
            risky: false,
            elevated,
            production,
            can_session_allow_ro_priv: elevated && read_only && !production,
        },
        AiPolicyMode::Open => {
            if production && (!read_only || elevated) {
                ToolApprovalDecision::NeedsConfirmation {
                    risky: false,
                    elevated,
                    production: true,
                    can_session_allow_ro_priv: elevated && read_only,
                }
            } else {
                ToolApprovalDecision::AutoApprove
            }
        }
        AiPolicyMode::Standard => {
            if elevated {
                if read_only && session_allow_ro_priv {
                    ToolApprovalDecision::AutoApprove
                } else {
                    ToolApprovalDecision::NeedsConfirmation {
                        risky: false,
                        elevated: true,
                        production,
                        can_session_allow_ro_priv: read_only,
                    }
                }
            } else if read_only {
                ToolApprovalDecision::AutoApprove
            } else {
                ToolApprovalDecision::NeedsConfirmation {
                    risky: false,
                    elevated: false,
                    production,
                    can_session_allow_ro_priv: false,
                }
            }
        }
    }
}

/// Return saved switch-user actions eligible for the given connection.
/// Credentials are NEVER included in the returned metadata.
pub fn available_switch_actions(
    config: &ConfigLoadResult,
    connection_id: &str,
) -> Vec<SwitchActionInfo> {
    let Some(conn) = config
        .state
        .connections
        .iter()
        .find(|c| c.id == connection_id)
    else {
        return Vec::new();
    };
    let mut actions: Vec<(u8, SwitchActionInfo)> = config
        .state
        .commands
        .commands
        .iter()
        .filter(|cmd| cmd.matches_context(Some(&conn.id), Some(&conn.group)))
        .filter_map(|cmd| {
            let plan = switch_user::resolve_switch(cmd)?;
            let name = if cmd.title.trim().is_empty() {
                cmd.name.trim()
            } else {
                cmd.title.trim()
            };
            let display_name = if name.is_empty() {
                plan.display()
            } else {
                name.to_owned()
            };
            let is_default = !conn.login_command_id.is_empty() && conn.login_command_id == cmd.id;
            Some((
                if is_default { 0 } else { cmd.scope.priority() + 1 },
                SwitchActionInfo {
                    id: cmd.id.clone(),
                    name: display_name,
                    target_user: plan.target.clone(),
                    strategy_display: plan.display(),
                    is_default,
                },
            ))
        })
        .collect();
    actions.sort_by_key(|(prio, _)| *prio);
    actions.into_iter().map(|(_, info)| info).collect()
}

pub fn openai_tool_definitions(
    allow_privilege_escalation: bool,
    has_ssh_connection: bool,
) -> Vec<Value> {
    let switch_schema = json!({
        "type": "string",
        "description": if allow_privilege_escalation {
            "Optional saved switch-user action ID from the host metadata to escalate privileges securely."
        } else {
            "Leave empty (privilege escalation is disabled)."
        }
    });
    let exec_description = if allow_privilege_escalation {
        "Execute a shell command on the active server. Prefer read-only inspection commands first. If permission is denied and a switch_action_id is available, pass switch_action_id to request desktop-isolated privilege escalation."
    } else {
        "Execute a shell command on the active target without switching users. Prefer read-only inspection commands first. Do not pass switch_action_id: privilege escalation is unavailable for this target."
    };
    let mut tools = vec![json!({
        "type": "function",
        "function": {
            "name": "exec_command",
            "description": exec_description,
            "parameters": {
                "type": "object",
                "properties": {
                    "command": { "type": "string", "description": "Single shell command to run" },
                    "switch_action_id": switch_schema,
                    "reason": { "type": "string", "description": "Short explanation of why this command is needed" }
                },
                "required": ["command"]
            }
        }
    })];

    if has_ssh_connection {
        tools.extend([
            json!({
                "type": "function",
                "function": {
                    "name": "check_server",
                    "description": "Run a structured read-only Linux health check (CPU, memory, disk mounts, load, systemd services, top processes, journalctl).",
                    "parameters": {
                        "type": "object",
                        "properties": {
                            "services": { "type": "array", "items": { "type": "string" } },
                            "mounts": { "type": "array", "items": { "type": "string" } },
                            "top_processes": { "type": "integer", "minimum": 1, "maximum": 20 },
                            "journal_unit": { "type": "string" },
                            "journal_lines": { "type": "integer", "minimum": 1, "maximum": 200 },
                            "reason": { "type": "string" }
                        }
                    }
                }
            }),
            json!({
                "type": "function",
                "function": {
                    "name": "read_file",
                    "description": "Read a remote text configuration or log file over SFTP without polluting the terminal.",
                    "parameters": {
                        "type": "object",
                        "properties": {
                            "switch_action_id": switch_schema,
                            "remote_path": { "type": "string" },
                            "max_bytes": { "type": "integer", "minimum": 1, "maximum": 65536 },
                            "reason": { "type": "string" }
                        },
                        "required": ["remote_path"]
                    }
                }
            }),
            json!({
                "type": "function",
                "function": {
                    "name": "write_file",
                    "description": "Write updated text content to a remote file over SFTP (desktop shows diff & requests confirmation; always backs up an existing file before replacing it).",
                    "parameters": {
                        "type": "object",
                        "properties": {
                            "switch_action_id": switch_schema,
                            "remote_path": { "type": "string" },
                            "content": { "type": "string" },
                            "overwrite": { "type": "boolean" },
                            "reason": { "type": "string" }
                        },
                        "required": ["remote_path", "content"]
                    }
                }
            }),
            json!({
                "type": "function",
                "function": {
                    "name": "list_files",
                    "description": "List files and directories at a remote path over SFTP.",
                    "parameters": {
                        "type": "object",
                        "properties": {
                            "switch_action_id": switch_schema,
                            "path": { "type": "string" },
                            "reason": { "type": "string" }
                        },
                        "required": ["path"]
                    }
                }
            }),
            json!({
                "type": "function",
                "function": {
                    "name": "propose_memory",
                    "description": "Propose a concise, durable operational fact discovered about this host (e.g. deployment path, blue/green ports, critical caution) for the user to save into Host Memory.",
                    "parameters": {
                        "type": "object",
                        "properties": {
                            "note": { "type": "string", "description": "Concise operational fact to remember" }
                        },
                        "required": ["note"]
                    }
                }
            }),
        ]);
    }
    for tool in &mut tools {
        if let Some(fields) = tool["function"]["parameters"]["properties"].as_object_mut() {
            if !allow_privilege_escalation {
                fields.remove("switch_action_id");
            }
            fields.insert("remaining_steps".into(), json!({
                "type": "array",
                "description": super::ToolRequest::PLAN_HINT,
                "maxItems": super::ToolRequest::MAX_STEPS,
                "items": { "type": "string", "minLength": 1, "maxLength": super::ToolRequest::MAX_TITLE_CHARS }
            }));
        }
    }
    tools
}

pub fn parse_openai_tool_call(name: &str, raw_args: &str) -> Option<AiToolCall> {
    let args: Value = serde_json::from_str(raw_args).ok()?;
    parse_tool_arguments(name, &args)
}

pub(super) fn parse_tool_arguments(name: &str, args: &Value) -> Option<AiToolCall> {
    let str_opt = |key: &str| {
        args.get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    // Do not reinterpret a whitespace-padded path as a different file.
    let path = |key: &str| {
        let value = args.get(key)?.as_str()?;
        (!value.is_empty() && value.trim() == value).then(|| value.to_owned())
    };
    let reason = str_opt("reason").unwrap_or_default();
    let switch_action_id = match args.get("switch_action_id") {
        None | Some(Value::Null) => None,
        Some(Value::String(_)) => str_opt("switch_action_id"),
        Some(_) => return None,
    };
    match name {
        "exec_command" => Some(AiToolCall::ExecCommand {
            command: str_opt("command")?,
            switch_action_id,
            reason,
        }),
        "read_file" => Some(AiToolCall::ReadFile {
            switch_action_id,
            remote_path: path("remote_path")?,
            max_bytes: args
                .get("max_bytes")
                .and_then(Value::as_u64)
                .map(|v| (v as usize).clamp(256, 65536)),
            reason,
        }),
        "write_file" => Some(AiToolCall::WriteFile {
            switch_action_id,
            remote_path: path("remote_path")?,
            content: args.get("content")?.as_str()?.to_owned(),
            overwrite: args
                .get("overwrite")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            backup: true,
            reason,
        }),
        "list_files" => Some(AiToolCall::ListFiles {
            switch_action_id,
            path: path("path")?,
            reason,
        }),
        "check_server" => Some(AiToolCall::CheckServer {
            services: args
                .get("services")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default(),
            mounts: args
                .get("mounts")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default(),
            top_processes: args
                .get("top_processes")
                .and_then(Value::as_u64)
                .map(|v| v.clamp(1, 20) as u8),
            journal_unit: str_opt("journal_unit"),
            journal_lines: args
                .get("journal_lines")
                .and_then(Value::as_u64)
                .map(|v| v.clamp(1, 200) as u16),
            reason,
        }),
        "propose_memory" => Some(AiToolCall::ProposeMemory {
            note: str_opt("note")?,
        }),
        _ => None,
    }
}

/// Produce a compact unified-style diff preview between `old_text` and `new_text`.
pub fn compute_unified_diff(old_text: &str, new_text: &str) -> String {
    let old_lines: Vec<&str> = old_text.lines().collect();
    let new_lines: Vec<&str> = new_text.lines().collect();
    let mut out = Vec::new();
    let mut i = 0;
    let mut j = 0;
    while i < old_lines.len() || j < new_lines.len() {
        if i < old_lines.len() && j < new_lines.len() && old_lines[i] == new_lines[j] {
            if out.len() < 80 {
                out.push(format!("  {}", old_lines[i]));
            }
            i += 1;
            j += 1;
        } else {
            // Look ahead slightly to resynchronize.
            let mut matched = false;
            for look in 1..=6 {
                if j + look < new_lines.len()
                    && i < old_lines.len()
                    && old_lines[i] == new_lines[j + look]
                {
                    for line in &new_lines[j..j + look] {
                        out.push(format!("+ {line}"));
                    }
                    j += look;
                    matched = true;
                    break;
                }
                if i + look < old_lines.len()
                    && j < new_lines.len()
                    && old_lines[i + look] == new_lines[j]
                {
                    for line in &old_lines[i..i + look] {
                        out.push(format!("- {line}"));
                    }
                    i += look;
                    matched = true;
                    break;
                }
            }
            if !matched {
                if i < old_lines.len() {
                    out.push(format!("- {}", old_lines[i]));
                    i += 1;
                }
                if j < new_lines.len() {
                    out.push(format!("+ {}", new_lines[j]));
                    j += 1;
                }
            }
        }
        if out.len() >= 120 {
            out.push("… (diff truncated)".to_owned());
            break;
        }
    }
    out.join("\n")
}

/// Turn-scoped reusable SSH handle for background AI commands.
/// Reuses one authenticated SSH connection across steps in the same turn,
/// invalidating automatically on route/credential/known_hosts changes or
/// disconnect, and closing cleanly when the turn finishes.
#[derive(Clone, Default)]
pub struct AiSshSession(Arc<std::sync::Mutex<AiSshSessionState>>);

struct CachedTurnSsh {
    route_fingerprint: [u8; 32],
    ssh: Arc<crate::ssh::AuthenticatedSsh>,
}

#[derive(Default)]
struct AiSshSessionState {
    cached: Option<CachedTurnSsh>,
    closed: bool,
}

impl AiSshSession {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn has_cached(&self) -> bool {
        self.0
            .lock()
            .ok()
            .is_some_and(|state| !state.closed && state.cached.is_some())
    }

    pub fn close(&self) {
        let existing = self.0.lock().ok().and_then(|mut state| {
            state.closed = true;
            state.cached.take()
        });
        if let Some(entry) = existing {
            disconnect_turn_ssh(entry.ssh, "ai turn ended");
        }
    }

    fn route_fingerprint(route: &SavedSshRoute, known_hosts: &Path) -> [u8; 32] {
        use sha2::{Digest, Sha256};
        let mut hasher = Sha256::new();
        hasher.update(route.keepalive.to_le_bytes());
        for node in route.hops.iter().chain([&route.target]) {
            for field in [
                node.id.as_str(),
                node.host.as_str(),
                node.username.as_str(),
                node.auth_type.as_str(),
                node.password.as_str(),
                node.private_key_path.as_str(),
                node.passphrase.as_str(),
            ] {
                hasher.update((field.len() as u64).to_le_bytes());
                hasher.update(field.as_bytes());
            }
            hasher.update(node.port.to_le_bytes());
        }
        let kh = known_hosts.to_string_lossy();
        hasher.update((kh.len() as u64).to_le_bytes());
        hasher.update(kh.as_bytes());
        if let Ok(meta) = std::fs::metadata(known_hosts) {
            hasher.update(meta.len().to_le_bytes());
            if let Ok(modified) = meta.modified()
                && let Ok(dur) = modified.duration_since(std::time::UNIX_EPOCH)
            {
                hasher.update(dur.as_nanos().to_le_bytes());
            }
        }
        hasher.finalize().into()
    }

    async fn acquire(
        &self,
        route: &SavedSshRoute,
        known_hosts: &Path,
        progress: Option<&super::AiCommandProgress>,
    ) -> Result<(Arc<crate::ssh::AuthenticatedSsh>, bool), &'static str> {
        let fp = Self::route_fingerprint(route, known_hosts);
        let stale = {
            let mut state = self.0.lock().map_err(|_| "SSH_FAILED")?;
            if state.closed {
                return Err("NOT_AVAILABLE");
            }
            if let Some(entry) = state.cached.as_ref()
                && entry.route_fingerprint == fp
            {
                let ssh = entry.ssh.clone();
                if let Some(p) = progress {
                    p.set_stage(super::AiCommandStage::ReusingSsh);
                }
                return Ok((ssh, true));
            }
            state.cached.take()
        };
        if let Some(entry) = stale {
            disconnect_turn_ssh(entry.ssh, "ai route changed");
        }
        if let Some(p) = progress {
            p.set_stage(super::AiCommandStage::ConnectingSsh);
        }
        let connected = tokio::time::timeout(
            std::time::Duration::from_secs(120),
            ssh_mcp::connect(route, known_hosts),
        )
        .await
        .map_err(|_| "TIMEOUT")??;
        let ssh = Arc::new(connected);
        let replaced = {
            let mut state = self.0.lock().map_err(|_| "SSH_FAILED")?;
            if state.closed {
                drop(state);
                disconnect_turn_ssh(ssh, "ai turn ended");
                return Err("NOT_AVAILABLE");
            }
            state.cached.replace(CachedTurnSsh {
                route_fingerprint: fp,
                ssh: ssh.clone(),
            })
        };
        if let Some(entry) = replaced {
            disconnect_turn_ssh(entry.ssh, "ai session replaced");
        }
        Ok((ssh, false))
    }

    fn invalidate(&self, stale: &Arc<crate::ssh::AuthenticatedSsh>) {
        let removed = self.0.lock().ok().and_then(|mut state| {
            let matches = state
                .cached
                .as_ref()
                .is_some_and(|entry| Arc::ptr_eq(&entry.ssh, stale));
            matches.then(|| state.cached.take()).flatten()
        });
        if let Some(entry) = removed {
            disconnect_turn_ssh(entry.ssh, "ai session stale");
        }
    }
}

fn disconnect_turn_ssh(ssh: Arc<crate::ssh::AuthenticatedSsh>, reason: &'static str) {
    let task = async move {
        let _ = tokio::time::timeout(std::time::Duration::from_millis(400), async {
            let _ = ssh
                .handle
                .disconnect(russh::Disconnect::ByApplication, reason, "en")
                .await;
            crate::ssh::disconnect_jump_refs(&ssh.jump_handles).await;
        })
        .await;
    };
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        handle.spawn(task);
    } else if let Ok(rt) = crate::ssh::ssh_runtime() {
        rt.spawn(task);
    }
}

fn is_stale_reused_error(code: &str, dispatched: bool, cancel: &AtomicBool) -> bool {
    !dispatched
        && !cancel.load(Ordering::Acquire)
        && !matches!(
            code,
            "NOT_AVAILABLE"
                | "AUTHORIZATION_CHANGED"
                | "INVALID_ARGUMENTS"
                | "EXEC_REFUSED"
                | "AUTH_FAILED"
                | "HOST_KEY_REQUIRED"
        )
}

/// Error from a background tool run. `preflight = true` guarantees the remote
/// operation was never dispatched (nothing executed or written).
#[derive(Debug)]
pub struct ToolExecError {
    pub message: String,
    pub preflight: bool,
}

impl ToolExecError {
    pub fn preflight(message: String) -> Self {
        Self {
            message,
            preflight: true,
        }
    }
}

impl From<String> for ToolExecError {
    fn from(message: String) -> Self {
        Self {
            message,
            preflight: false,
        }
    }
}

impl From<ToolExecError> for String {
    fn from(err: ToolExecError) -> Self {
        err.message
    }
}

/// Execute an approved AI tool over the background SSH / SFTP channel,
/// reusing MCP's isolated switch-user escalation and file transport.
pub fn start_execute_tool(
    connection_id: String,
    call: AiToolCall,
    cancel: Arc<AtomicBool>,
    preview: Option<AiFilePreview>,
) -> Result<tokio::task::JoinHandle<Result<AiToolResult, ToolExecError>>, crate::CoreError> {
    start_execute_tool_with_session(connection_id, call, cancel, preview, None, None)
}

pub fn start_execute_tool_with_progress(
    connection_id: String,
    call: AiToolCall,
    cancel: Arc<AtomicBool>,
    preview: Option<AiFilePreview>,
    progress: Option<super::AiCommandProgress>,
) -> Result<tokio::task::JoinHandle<Result<AiToolResult, ToolExecError>>, crate::CoreError> {
    start_execute_tool_with_session(connection_id, call, cancel, preview, progress, None)
}

pub fn start_execute_tool_with_session(
    connection_id: String,
    call: AiToolCall,
    cancel: Arc<AtomicBool>,
    preview: Option<AiFilePreview>,
    progress: Option<super::AiCommandProgress>,
    session: Option<AiSshSession>,
) -> Result<tokio::task::JoinHandle<Result<AiToolResult, ToolExecError>>, crate::CoreError> {
    Ok(crate::ssh::ssh_runtime()?.spawn(async move {
        execute_tool_background(&connection_id, call, cancel, preview, progress, session).await
    }))
}

/// Probe OS, kernel, runtime, and uptime over read-only background SSH for Host Memory.
pub fn start_probe_host_profile(
    connection_id: String,
) -> Result<tokio::task::JoinHandle<Result<Value, String>>, crate::CoreError> {
    Ok(crate::ssh::ssh_runtime()?.spawn(async move {
        let cmd = r#"os=$(grep -E '^PRETTY_NAME=' /etc/os-release 2>/dev/null | head -n1 | cut -d= -f2- | tr -d '"'); [ -z "$os" ] && os=$(uname -s); kernel=$(uname -r); arch=$(uname -m); rt=""; command -v docker >/dev/null 2>&1 && rt="${rt}Docker "; command -v nginx >/dev/null 2>&1 && rt="${rt}Nginx "; command -v openresty >/dev/null 2>&1 && rt="${rt}OpenResty "; command -v java >/dev/null 2>&1 && rt="${rt}Java "; command -v mysql >/dev/null 2>&1 && rt="${rt}MySQL "; command -v psql >/dev/null 2>&1 && rt="${rt}PostgreSQL "; command -v redis-server >/dev/null 2>&1 && rt="${rt}Redis "; printf 'OS=%s\nKERNEL=%s\nARCH=%s\nRUNTIME=%s\n' "$os" "$kernel" "$arch" "${rt:-Linux}""#;
        let result = execute_tool_background(
            &connection_id,
            AiToolCall::ExecCommand {
                command: cmd.to_owned(),
                switch_action_id: None,
                reason: "Probe host system profile".to_owned(),
            },
            Arc::new(AtomicBool::new(false)),
            None,
            None,
            None,
        )
        .await?;
        let mut os = String::new();
        let mut kernel = String::new();
        let mut arch = String::new();
        let mut runtime = String::new();
        for line in result.output.lines() {
            if let Some(v) = line.strip_prefix("OS=") {
                os = v.trim().to_owned();
            } else if let Some(v) = line.strip_prefix("KERNEL=") {
                kernel = v.trim().to_owned();
            } else if let Some(v) = line.strip_prefix("ARCH=") {
                arch = v.trim().to_owned();
            } else if let Some(v) = line.strip_prefix("RUNTIME=") {
                runtime = v.trim().to_owned();
            }
        }
        Ok(json!({
            "os": if os.is_empty() { "Linux".to_owned() } else { os },
            "kernel": kernel,
            "arch": arch,
            "runtime": runtime,
            "probedAt": jiff::Timestamp::now().to_string(),
        }))
    }))
}

/// Credentials stay in the desktop task and are never carried by an approval.
struct ToolTarget {
    route: SavedSshRoute,
    known_hosts: PathBuf,
    switch: Option<(switch_user::SwitchPlan, Option<String>)>,
}

impl ToolTarget {
    fn resolve(
        store: &ConfigStore,
        connection_id: &str,
        call: &AiToolCall,
    ) -> Result<Self, String> {
        let state = store
            .ssh_snapshot()
            .map_err(|_| "无法读取 SSH 配置快照。")?;
        let mut targets = state.connections.iter().filter(|c| c.id == connection_id);
        let target = targets
            .next()
            .filter(|_| targets.next().is_none())
            .cloned()
            .ok_or("找不到唯一的 SSH 连接配置，请检查已保存的连接。")?;
        let switch = if let Some(id) = call.switch_action_id() {
            let mut actions = state.commands.commands.iter().filter(|c| c.id == id);
            let cmd = actions
                .next()
                .filter(|cmd| {
                    actions.next().is_none()
                        && cmd.matches_context(Some(&target.id), Some(&target.group))
                })
                .ok_or("找不到指定的提权快捷命令。")?;
            let plan = switch_user::resolve_switch(cmd).ok_or("提权命令格式无效。")?;
            let resolved = store
                .decrypt_command_secrets(cmd)
                .map_err(|_| "无法解密已保存的提权凭据。")?;
            let password = switch_user::switch_password(&resolved)
                .map_err(|_| "提权密码缺失，请检查快捷命令配置。")?;
            Some((plan, password))
        } else {
            None
        };
        let route = store
            .saved_route_from_snapshot(&target, false, state)
            .map_err(|_| "无法解析目标主机连接路由（含跳板机）。")?;
        Ok(Self {
            route,
            known_hosts: store.config_dir().join("known_hosts"),
            switch,
        })
    }
}

fn format_ssh_exec_error(prefix: &str, code: &str, partial: &str, cancelled: bool) -> String {
    if cancelled {
        return "已取消执行。".to_owned();
    }
    let header = match code {
        ssh_mcp::COMMAND_TIMEOUT => "后台命令执行超时，已终止。",
        ssh_mcp::OUTPUT_TOO_LARGE => "后台命令输出超过上限，已终止。",
        _ => return format!("{prefix}：{code}"),
    };
    if partial.trim().is_empty() {
        header.to_owned()
    } else {
        format!("{header}\n{partial}")
    }
}

async fn execute_tool_background(
    connection_id: &str,
    call: AiToolCall,
    cancel: Arc<AtomicBool>,
    preview: Option<AiFilePreview>,
    progress: Option<super::AiCommandProgress>,
    session: Option<AiSshSession>,
) -> Result<AiToolResult, ToolExecError> {
    let check_cancelled = || -> Result<(), ToolExecError> {
        if cancel.load(Ordering::Acquire) {
            Err(ToolExecError::from("已取消执行。".to_owned()))
        } else {
            Ok(())
        }
    };
    check_cancelled()?;
    let started = std::time::Instant::now();
    let tool_name = call.name().to_owned();
    let target = ToolTarget::resolve(&ConfigStore::default_store(), connection_id, &call)
        .map_err(ToolExecError::preflight)?;
    match call {
        AiToolCall::ExecCommand { command, .. } => {
            let ToolTarget {
                route,
                known_hosts,
                switch,
            } = target;
            let mut preview = Preview {
                progress: progress.clone(),
                ai_exec: true,
                ..Preview::default()
            };
            let (out, switched_user) = if let Some((plan, password)) = switch {
                let res = run_exec_switched_with_session(
                    &route,
                    &known_hosts,
                    &plan,
                    password.as_deref(),
                    &command,
                    &mut preview,
                    &cancel,
                    progress.as_ref(),
                    session.as_ref(),
                )
                .await
                .map_err(|code| {
                    format_ssh_exec_error(
                        "后台提权执行失败",
                        code,
                        &preview.text,
                        cancel.load(Ordering::Acquire),
                    )
                })?;
                (res, Some(plan.target))
            } else {
                let res = run_exec_with_session(
                    &route,
                    &known_hosts,
                    &command,
                    &mut preview,
                    &cancel,
                    progress.as_ref(),
                    session.as_ref(),
                )
                .await
                .map_err(|code| {
                    format_ssh_exec_error(
                        "后台 SSH 执行失败",
                        code,
                        &preview.text,
                        cancel.load(Ordering::Acquire),
                    )
                })?;
                (res, None)
            };
            check_cancelled()?;
            let exit_code = out["exitCode"].as_i64().map(|v| v as i32);
            let success = out["success"].as_bool().unwrap_or(exit_code == Some(0));
            Ok(AiToolResult {
                tool: tool_name,
                success,
                exit_code,
                output: preview.text,
                switched_user,
                backup_path: None,
                rollback: None,
                duration_ms: started.elapsed().as_millis() as u64,
            })
        }
        AiToolCall::CheckServer {
            services,
            mounts,
            top_processes,
            journal_unit,
            journal_lines,
            ..
        } => {
            let request = CheckRequest {
                primary: None,
                services,
                mounts,
                top_processes,
                journal: journal_unit.map(|unit| Journal {
                    unit,
                    lines: journal_lines.unwrap_or(40).clamp(1, 200),
                }),
            };
            let res = run_check_with_session(
                &target.route,
                &target.known_hosts,
                &request,
                &cancel,
                progress.as_ref(),
                session.as_ref(),
            )
            .await
            .map_err(|code| {
                if cancel.load(Ordering::Acquire) {
                    "已取消执行。".to_owned()
                } else {
                    format!("后台健康检查失败：{code}")
                }
            })?;
            check_cancelled()?;
            Ok(AiToolResult {
                tool: tool_name,
                success: true,
                exit_code: Some(0),
                output: serde_json::to_string_pretty(&res).unwrap_or_default(),
                switched_user: None,
                backup_path: None,
                rollback: None,
                duration_ms: started.elapsed().as_millis() as u64,
            })
        }
        AiToolCall::ReadFile { .. }
        | AiToolCall::WriteFile { .. }
        | AiToolCall::ListFiles { .. } => {
            let mut result = files::execute(&target, &call, &cancel, preview.as_ref()).await?;
            result.duration_ms = started.elapsed().as_millis() as u64;
            Ok(result)
        }
        AiToolCall::ProposeMemory { note } => Ok(AiToolResult {
            tool: tool_name,
            success: true,
            exit_code: Some(0),
            output: note,
            switched_user: None,
            backup_path: None,
            rollback: None,
            duration_ms: started.elapsed().as_millis() as u64,
        }),
    }
}

async fn run_exec_with_session(
    route: &SavedSshRoute,
    known_hosts: &Path,
    command: &str,
    preview: &mut Preview,
    cancel: &Arc<AtomicBool>,
    progress: Option<&super::AiCommandProgress>,
    session: Option<&AiSshSession>,
) -> Result<Value, &'static str> {
    let Some(session) = session else {
        let flag = cancel.clone();
        return ssh_mcp::execute_tracked(
            route,
            known_hosts,
            Operation::Exec {
                command: command.to_owned(),
                preview: Some(preview),
            },
            move || !flag.load(Ordering::Acquire),
            None,
            None,
        )
        .await;
    };
    let (ssh, reused) = session.acquire(route, known_hosts, progress).await?;
    let dispatched = AtomicBool::new(false);
    let flag = cancel.clone();
    let res = ssh_mcp::execute_tracked(
        route,
        known_hosts,
        Operation::Exec {
            command: command.to_owned(),
            preview: Some(preview),
        },
        move || !flag.load(Ordering::Acquire),
        Some(&ssh),
        Some(&dispatched),
    )
    .await;
    match res {
        Err(code) if reused && is_stale_reused_error(code, dispatched.load(Ordering::Acquire), cancel) => {
            session.invalidate(&ssh);
            let (fresh, _) = session.acquire(route, known_hosts, progress).await?;
            let flag = cancel.clone();
            ssh_mcp::execute_tracked(
                route,
                known_hosts,
                Operation::Exec {
                    command: command.to_owned(),
                    preview: Some(preview),
                },
                move || !flag.load(Ordering::Acquire),
                Some(&fresh),
                None,
            )
            .await
        }
        other => other,
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_exec_switched_with_session(
    route: &SavedSshRoute,
    known_hosts: &Path,
    plan: &switch_user::SwitchPlan,
    password: Option<&str>,
    command: &str,
    preview: &mut Preview,
    cancel: &Arc<AtomicBool>,
    progress: Option<&super::AiCommandProgress>,
    session: Option<&AiSshSession>,
) -> Result<Value, &'static str> {
    let Some(session) = session else {
        let flag = cancel.clone();
        return ssh_mcp::execute_switched_tracked(
            route,
            known_hosts,
            plan,
            password,
            command,
            Some(preview),
            move || !flag.load(Ordering::Acquire),
            None,
            None,
        )
        .await;
    };
    let (ssh, reused) = session.acquire(route, known_hosts, progress).await?;
    let dispatched = AtomicBool::new(false);
    let flag = cancel.clone();
    let res = ssh_mcp::execute_switched_tracked(
        route,
        known_hosts,
        plan,
        password,
        command,
        Some(preview),
        move || !flag.load(Ordering::Acquire),
        Some(&ssh),
        Some(&dispatched),
    )
    .await;
    match res {
        Err(code) if reused && is_stale_reused_error(code, dispatched.load(Ordering::Acquire), cancel) => {
            session.invalidate(&ssh);
            let (fresh, _) = session.acquire(route, known_hosts, progress).await?;
            let flag = cancel.clone();
            ssh_mcp::execute_switched_tracked(
                route,
                known_hosts,
                plan,
                password,
                command,
                Some(preview),
                move || !flag.load(Ordering::Acquire),
                Some(&fresh),
                None,
            )
            .await
        }
        other => other,
    }
}

async fn run_check_with_session(
    route: &SavedSshRoute,
    known_hosts: &Path,
    request: &CheckRequest,
    cancel: &Arc<AtomicBool>,
    progress: Option<&super::AiCommandProgress>,
    session: Option<&AiSshSession>,
) -> Result<Value, &'static str> {
    let Some(session) = session else {
        let flag = cancel.clone();
        return ssh_mcp::execute_tracked(
            route,
            known_hosts,
            Operation::Check { request },
            move || !flag.load(Ordering::Acquire),
            None,
            None,
        )
        .await;
    };
    let (ssh, reused) = session.acquire(route, known_hosts, progress).await?;
    if let Some(p) = progress {
        p.set_stage(super::AiCommandStage::WaitingOutput);
    }
    let dispatched = AtomicBool::new(false);
    let flag = cancel.clone();
    let res = ssh_mcp::execute_tracked(
        route,
        known_hosts,
        Operation::Check { request },
        move || !flag.load(Ordering::Acquire),
        Some(&ssh),
        Some(&dispatched),
    )
    .await;
    match res {
        Err(code) if reused && is_stale_reused_error(code, dispatched.load(Ordering::Acquire), cancel) => {
            session.invalidate(&ssh);
            let (fresh, _) = session.acquire(route, known_hosts, progress).await?;
            if let Some(p) = progress {
                p.set_stage(super::AiCommandStage::WaitingOutput);
            }
            let flag = cancel.clone();
            ssh_mcp::execute_tracked(
                route,
                known_hosts,
                Operation::Check { request },
                move || !flag.load(Ordering::Acquire),
                Some(&fresh),
                None,
            )
            .await
        }
        other => other,
    }
}

#[derive(Clone, Debug)]
pub struct KnowledgeHit<'a> {
    pub id: &'a str,
    pub title: &'a str,
    pub content: &'a str,
    pub scope: &'a str,
    pub score: usize,
    pub title_or_tag_hit: bool,
    pub matched_terms: Vec<String>,
}

fn is_cjk(c: char) -> bool {
    matches!(
        c as u32,
        0x4E00..=0x9FFF | 0x3400..=0x4DBF | 0xF900..=0xFAFF
    )
}

fn is_stop_term(term: &str) -> bool {
    matches!(
        term,
        "一下"
            | "一个"
            | "一次"
            | "当前"
            | "目前"
            | "如何"
            | "怎么"
            | "什么"
            | "帮我"
            | "请帮"
            | "可以"
            | "需要"
            | "进行"
            | "使用"
            | "这个"
            | "那个"
            | "是否"
            | "已经"
            | "我们"
            | "以及"
            | "关于"
            | "查看"
            | "检查"
            | "做一"
            | "the"
            | "and"
            | "for"
            | "with"
            | "this"
            | "that"
            | "please"
    )
}

/// Extract hybrid ASCII words (>=2 chars) and CJK 2-grams (or single CJK char)
/// so Chinese operational queries accurately match knowledge documents.
pub fn extract_search_terms(query: &str) -> Vec<String> {
    let lower = query.to_lowercase();
    let mut terms = BTreeSet::new();
    let mut ascii_buf = String::new();
    let mut cjk_buf: Vec<char> = Vec::new();
    let flush_ascii = |buf: &mut String, out: &mut BTreeSet<String>| {
        if buf.len() >= 2 && !is_stop_term(buf.as_str()) {
            out.insert(std::mem::take(buf));
        } else {
            buf.clear();
        }
    };
    let flush_cjk = |buf: &mut Vec<char>, out: &mut BTreeSet<String>| {
        if buf.len() == 1 {
            out.insert(buf[0].to_string());
        } else if buf.len() >= 2 {
            for pair in buf.windows(2) {
                let mut s = String::with_capacity(6);
                s.push(pair[0]);
                s.push(pair[1]);
                if !is_stop_term(&s) {
                    out.insert(s);
                }
            }
        }
        buf.clear();
    };
    for ch in lower.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.') {
            flush_cjk(&mut cjk_buf, &mut terms);
            ascii_buf.push(ch);
        } else if is_cjk(ch) {
            flush_ascii(&mut ascii_buf, &mut terms);
            cjk_buf.push(ch);
        } else {
            flush_ascii(&mut ascii_buf, &mut terms);
            flush_cjk(&mut cjk_buf, &mut terms);
        }
    }
    flush_ascii(&mut ascii_buf, &mut terms);
    flush_cjk(&mut cjk_buf, &mut terms);
    terms.into_iter().collect()
}

/// Match knowledge documents using hybrid ASCII + CJK 2-gram scoring and optional scope filter.
pub fn match_knowledge_docs<'a>(
    query: &str,
    connection_id: Option<&str>,
    connection_group: Option<&str>,
    docs: &'a [Value],
) -> Vec<KnowledgeHit<'a>> {
    let terms = extract_search_terms(query);
    if terms.is_empty() {
        return Vec::new();
    }
    let mut hits: Vec<KnowledgeHit<'a>> = docs
        .iter()
        .filter_map(|doc| {
            let content = doc["content"].as_str()?;
            let id = doc["id"].as_str().unwrap_or_default();
            let title = doc["title"].as_str().unwrap_or_default();
            let scope = doc["scope"].as_str().unwrap_or("global");
            let scope_target = doc["scopeTarget"].as_str().unwrap_or_default();
            // Enforce scope filtering when a connection context is provided.
            if scope == "host"
                && !scope_target.is_empty()
                && connection_id.is_some_and(|id| id != scope_target)
            {
                return None;
            }
            if scope == "group"
                && !scope_target.is_empty()
                && connection_group.is_some_and(|g| !g.eq_ignore_ascii_case(scope_target))
            {
                return None;
            }
            let title_lower = title.to_lowercase();
            let body_lower = content.to_lowercase();
            let tags_lower = doc["tags"].as_str().unwrap_or_default().to_lowercase();
            let mut score = 0usize;
            let mut title_or_tag_hit = false;
            let mut matched = Vec::new();
            for term in &terms {
                let in_title = title_lower.contains(term.as_str());
                let in_tags = tags_lower.contains(term.as_str());
                let in_body = body_lower.contains(term.as_str());
                if in_title || in_tags || in_body {
                    matched.push(term.clone());
                    if in_title || in_tags {
                        title_or_tag_hit = true;
                    }
                    score += if in_title { 3 } else if in_tags { 2 } else { 1 };
                }
            }
            if score == 0 {
                return None;
            }
            if scope == "host" && connection_id == Some(scope_target) {
                score += 2;
            } else if scope == "group" && connection_group == Some(scope_target) {
                score += 1;
            }
            Some(KnowledgeHit {
                id,
                title,
                content,
                scope,
                score,
                title_or_tag_hit,
                matched_terms: matched,
            })
        })
        .collect();
    hits.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.title.cmp(b.title)));
    hits
}

/// High-precision knowledge matching for automatic prompt injection.
/// Drops weak single-body-term noise so generic ops prompts do not cite unrelated docs.
pub fn match_knowledge_docs_relevant<'a>(
    query: &str,
    connection_id: Option<&str>,
    connection_group: Option<&str>,
    docs: &'a [Value],
) -> Vec<KnowledgeHit<'a>> {
    match_knowledge_docs(query, connection_id, connection_group, docs)
        .into_iter()
        .filter(|hit| hit.title_or_tag_hit || hit.score >= 3 || hit.matched_terms.len() >= 2)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn planning_metadata_is_optional_for_all_tool_schemas() {
        for tool in openai_tool_definitions(true, true) {
            let params = &tool["function"]["parameters"];
            let steps = &params["properties"]["remaining_steps"];
            assert_eq!(steps["type"], "array");
            assert_eq!(steps["maxItems"], 12);
            assert_eq!(steps["items"]["maxLength"], 96);
            assert!(
                !params["required"]
                    .as_array()
                    .is_some_and(|names| names.iter().any(|name| name == "remaining_steps"))
            );
        }
    }

    #[test]
    fn sensitive_file_does_not_inherit_a_log_read_grant() {
        let call = AiToolCall::ReadFile {
            remote_path: "/home/app/.pgpass".into(), switch_action_id: Some("ops".into()),
            max_bytes: None, reason: String::new(),
        };
        assert!(matches!(evaluate_tool_policy(&call, AiPolicyMode::Standard,false,true),
            ToolApprovalDecision::NeedsConfirmation {can_session_allow_ro_priv:false,..}));
    }

    #[test]
    fn tool_schemas_match_the_execution_channel_and_elevation_policy() {
        let pty = openai_tool_definitions(false, false);
        assert_eq!(pty.len(), 1);
        assert_eq!(pty[0]["function"]["name"], "exec_command");
        assert!(pty[0]["function"]["description"]
            .as_str()
            .is_some_and(|desc| desc.contains("Do not pass switch_action_id")));
        for tool in openai_tool_definitions(false, true) {
            assert!(
                tool["function"]["parameters"]["properties"]
                    .get("switch_action_id")
                    .is_none()
            );
        }
        let ssh = openai_tool_definitions(true, true);
        assert!(ssh.iter().any(|t| t["function"]["name"] == "write_file"));
        assert!(
            ssh[0]["function"]["parameters"]["properties"]
                .get("switch_action_id")
                .is_some()
        );
    }

    #[test]
    fn chinese_two_gram_matches_knowledge_without_spaces() {
        let docs = vec![
            json!({
                "id": "1",
                "title": "核心网关 Nginx 502 排查手册",
                "content": "发布切蓝绿端口 8080 8081 后未 reload 导致 502 错误。",
                "scope": "global"
            }),
            json!({
                "id": "2",
                "title": "磁盘空间满了应急处理规范",
                "content": "使用 df -h 和 lsof +L1 检查磁盘空间占用。",
                "scope": "global"
            }),
        ];
        let hits = match_knowledge_docs("磁盘满了怎么办", None, None, &docs);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].title, "磁盘空间满了应急处理规范");
        assert!(hits[0].matched_terms.iter().any(|t| t == "磁盘"));

        let hits2 = match_knowledge_docs("网关报502怎么查", None, None, &docs);
        assert_eq!(hits2[0].title, "核心网关 Nginx 502 排查手册");
    }

    #[test]
    fn policy_auto_approves_routine_reads_and_gates_escalation_and_writes() {
        let ro = AiToolCall::ExecCommand {
            command: "df -h /".into(),
            switch_action_id: None,
            reason: String::new(),
        };
        assert_eq!(
            evaluate_tool_policy(&ro, AiPolicyMode::Standard, true, false),
            ToolApprovalDecision::AutoApprove
        );
        assert!(matches!(
            evaluate_tool_policy(&ro, AiPolicyMode::Strict, false, false),
            ToolApprovalDecision::NeedsConfirmation { .. }
        ));

        let elevated_ro = AiToolCall::ExecCommand {
            command: "tail -n 60 /var/log/nginx/error.log".into(),
            switch_action_id: Some("su-root".into()),
            reason: String::new(),
        };
        assert!(matches!(
            evaluate_tool_policy(&elevated_ro, AiPolicyMode::Standard, true, false),
            ToolApprovalDecision::NeedsConfirmation {
                elevated: true,
                production: true,
                can_session_allow_ro_priv: true,
                ..
            }
        ));
        assert_eq!(
            evaluate_tool_policy(&elevated_ro, AiPolicyMode::Standard, true, true),
            ToolApprovalDecision::AutoApprove
        );

        let risky = AiToolCall::ExecCommand {
            command: "rm -rf /tmp/data".into(),
            switch_action_id: None,
            reason: String::new(),
        };
        assert!(matches!(
            evaluate_tool_policy(&risky, AiPolicyMode::Open, false, true),
            ToolApprovalDecision::NeedsConfirmation { risky: true, .. }
        ));
    }

    #[test]
    fn unified_diff_shows_removed_and_added_lines() {
        let diff = compute_unified_diff(
            "upstream app {\n  server 127.0.0.1:8080;\n}",
            "upstream app {\n  server 127.0.0.1:8081;\n}",
        );
        assert!(diff.contains("-   server 127.0.0.1:8080;"));
        assert!(diff.contains("+   server 127.0.0.1:8081;"));
    }

    #[test]
    fn relevant_knowledge_drops_weak_noise_and_display_title_prefers_reason() {
        let docs = vec![json!({
            "id": "ui-doc",
            "title": "终端资产前端对接接口设计",
            "content": "当前接口返回主机列表字段与分页参数。",
            "scope": "global"
        })];
        let hits = match_knowledge_docs_relevant(
            "对当前主机做一次只读健康体检",
            None,
            None,
            &docs,
        );
        assert!(hits.is_empty(), "expected weak noise to be filtered: {hits:?}");

        let with_reason = AiToolCall::ExecCommand {
            command: "systemctl status mclcm --no-pager -l".into(),
            switch_action_id: None,
            reason: "检查 mclcm 服务状态".into(),
        };
        assert_eq!(with_reason.display_title(), "检查 mclcm 服务状态");
        let without_reason = AiToolCall::CheckServer {
            services: vec![],
            mounts: vec![],
            top_processes: None,
            journal_unit: None,
            journal_lines: None,
            reason: String::new(),
        };
        assert_eq!(without_reason.display_title(), "结构化健康体检");
    }

    #[tokio::test]
    async fn turn_ssh_session_fingerprints_routes_and_fails_closed_when_closed() {
        let dir = tempfile::tempdir().unwrap();
        let known_hosts = dir.path().join("known_hosts");
        std::fs::write(&known_hosts, "10.0.0.1 ssh-ed25519 AAAA\n").unwrap();
        let base_conn = kun_proto::Connection {
            id: "c1".into(),
            name: "srv".into(),
            host: "10.0.0.1".into(),
            port: 22,
            username: "ops".into(),
            auth_type: "password".into(),
            password: "pw1".into(),
            ..Default::default()
        };
        let route1 = SavedSshRoute {
            target: base_conn.clone(),
            hops: vec![],
            keepalive: 45,
            port_forwards: vec![],
        };
        let mut changed_conn = base_conn.clone();
        changed_conn.password = "pw2".into();
        let route2 = SavedSshRoute {
            target: changed_conn,
            hops: vec![],
            keepalive: 45,
            port_forwards: vec![],
        };
        let fp1 = AiSshSession::route_fingerprint(&route1, &known_hosts);
        let fp2 = AiSshSession::route_fingerprint(&route2, &known_hosts);
        assert_ne!(fp1, fp2);

        std::fs::write(&known_hosts, "10.0.0.1 ssh-ed25519 BBBB_CHANGED\n").unwrap();
        let fp1_after_kh = AiSshSession::route_fingerprint(&route1, &known_hosts);
        assert_ne!(fp1, fp1_after_kh);

        let cancel = AtomicBool::new(false);
        assert!(is_stale_reused_error("SSH_FAILED", false, &cancel));
        assert!(is_stale_reused_error("TIMEOUT", false, &cancel));
        assert!(!is_stale_reused_error("SSH_FAILED", true, &cancel));
        assert!(!is_stale_reused_error("AUTH_FAILED", false, &cancel));
        assert!(!is_stale_reused_error("HOST_KEY_REQUIRED", false, &cancel));
        assert!(!is_stale_reused_error("EXEC_REFUSED", false, &cancel));
        cancel.store(true, Ordering::Release);
        assert!(!is_stale_reused_error("SSH_FAILED", false, &cancel));

        let session = AiSshSession::new();
        assert!(!session.has_cached());
        session.close();
        let err = session
            .acquire(&route1, &known_hosts, None)
            .await
            .err()
            .unwrap();
        assert_eq!(err, "NOT_AVAILABLE");
    }
}
