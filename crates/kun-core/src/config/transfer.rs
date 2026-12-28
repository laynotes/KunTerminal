//! Portable connection import/export and migrations from common SSH clients.
//! Exports never include passwords or key passphrases.
use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

use kun_proto::{Connection, JumpHostMode};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::session::CoreError;

pub const EXPORT_FORMAT: &str = "kunterminal-connections";
pub const EXPORT_VERSION: u32 = 1;

#[derive(Debug, Clone, Default)]
pub struct ConnectionImport {
    pub connections: Vec<Connection>,
    pub groups: Vec<String>,
    pub skipped: usize,
    /// Rows rejected during parsing, with a human readable reason for the preview.
    pub issues: Vec<ImportIssue>,
}

#[derive(Debug, Clone)]
pub struct ImportIssue {
    pub name: String,
    pub reason: String,
}

/// Source applications we can read from directly on this machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ImportSourceKind {
    Xshell,
    OpenSsh,
    FinalShell,
    MobaXterm,
    SecureCrt,
    Tabby,
    WindTerm,
    Csv,
}

impl ImportSourceKind {
    pub const ALL: [Self; 8] = [
        Self::Xshell,
        Self::OpenSsh,
        Self::FinalShell,
        Self::MobaXterm,
        Self::SecureCrt,
        Self::Tabby,
        Self::WindTerm,
        Self::Csv,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::Xshell => "xshell",
            Self::OpenSsh => "openssh",
            Self::FinalShell => "finalshell",
            Self::MobaXterm => "mobaxterm",
            Self::SecureCrt => "securecrt",
            Self::Tabby => "tabby",
            Self::WindTerm => "windterm",
            Self::Csv => "csv",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Xshell => "Xshell",
            Self::OpenSsh => "OpenSSH",
            Self::FinalShell => "FinalShell",
            Self::MobaXterm => "MobaXterm",
            Self::SecureCrt => "SecureCRT",
            Self::Tabby => "Tabby",
            Self::WindTerm => "WindTerm",
            Self::Csv => "CSV / Excel",
        }
    }

    pub fn format_hint(self) -> &'static str {
        match self {
            Self::Xshell => ".xsh 会话文件",
            Self::OpenSsh => "~/.ssh/config",
            Self::FinalShell => "conn/*.json",
            Self::MobaXterm => "MobaXterm.ini",
            Self::SecureCrt => "Sessions 目录",
            Self::Tabby => "config.yaml",
            Self::WindTerm => "配置目录",
            Self::Csv => "CSV / XLSX 表格",
        }
    }

    pub fn default_paths(self) -> Vec<PathBuf> {
        let home = dirs::home_dir();
        let config = dirs::config_dir();
        let data = dirs::data_dir();
        let mut paths = Vec::new();
        match self {
            Self::Xshell => {
                if let Some(docs) = dirs::document_dir() {
                    paths.push(docs.join("NetSarang").join("Xshell").join("Sessions"));
                }
                if let Some(home) = &home {
                    paths.push(home.join("Documents/NetSarang/Xshell/Sessions"));
                }
            }
            Self::OpenSsh => {
                if let Some(home) = &home {
                    paths.push(home.join(".ssh/config"));
                }
            }
            Self::FinalShell => {
                if let Some(home) = &home {
                    paths.push(home.join(".finalshell/conn"));
                    paths.push(home.join("Library/Application Support/FinalShell/conn"));
                }
                if let Some(config) = &config {
                    paths.push(config.join("finalshell/conn"));
                }
                if let Some(data) = &data {
                    paths.push(data.join("finalshell/conn"));
                }
            }
            Self::MobaXterm => {
                if let Some(docs) = dirs::document_dir() {
                    paths.push(docs.join("MobaXterm.ini"));
                }
                if let Some(home) = &home {
                    paths.push(home.join("MobaXterm.ini"));
                }
                if let Some(config) = &config {
                    paths.push(config.join("MobaXterm").join("MobaXterm.ini"));
                }
            }
            Self::SecureCrt => {
                if let Some(config) = &config {
                    paths.push(config.join("VanDyke/SecureCRT/Sessions"));
                    paths.push(config.join("VanDyke/Config/Sessions"));
                }
                if let Some(home) = &home {
                    paths.push(home.join(".vandyke/SecureCRT/Sessions"));
                    paths.push(home.join("Library/Application Support/VanDyke/SecureCRT/Sessions"));
                }
            }
            Self::Tabby => {
                if let Some(config) = &config {
                    paths.push(config.join("tabby/config.yaml"));
                }
                if let Some(home) = &home {
                    paths.push(home.join(".config/tabby/config.yaml"));
                    paths.push(home.join("Library/Application Support/tabby/config.yaml"));
                    paths.push(home.join("Library/Application Support/Tabby/config.yaml"));
                }
            }
            Self::WindTerm => {
                if let Some(home) = &home {
                    paths.push(home.join(".windterm"));
                    paths.push(home.join("Library/Application Support/WindTerm"));
                }
                if let Some(config) = &config {
                    paths.push(config.join("WindTerm"));
                }
            }
            Self::Csv => {}
        }
        paths
    }
}

#[derive(Debug, Clone)]
pub struct DetectedImportSource {
    pub kind: ImportSourceKind,
    pub path: Option<PathBuf>,
    pub connection_count: usize,
}

/// Probe the usual install/export locations for supported clients.
pub fn detect_import_sources() -> Vec<DetectedImportSource> {
    ImportSourceKind::ALL
        .iter()
        .map(|&kind| {
            for path in kind.default_paths() {
                if !path.exists() {
                    continue;
                }
                if let Ok(import) = import_connections_from_path(&path)
                    && !import.connections.is_empty()
                {
                    return DetectedImportSource {
                        kind,
                        path: Some(path),
                        connection_count: import.connections.len(),
                    };
                }
            }
            DetectedImportSource {
                kind,
                path: None,
                connection_count: 0,
            }
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Export formats

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ExportFormat {
    KunTerminal,
    OpenSsh,
    Termius,
    Xshell,
    FinalShell,
    MobaXterm,
    SecureCrt,
    Tabby,
    WindTerm,
}

impl ExportFormat {
    pub const ALL: [Self; 9] = [
        Self::KunTerminal,
        Self::OpenSsh,
        Self::Termius,
        Self::Xshell,
        Self::FinalShell,
        Self::MobaXterm,
        Self::SecureCrt,
        Self::Tabby,
        Self::WindTerm,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::KunTerminal => "kun",
            Self::OpenSsh => "openssh",
            Self::Termius => "termius",
            Self::Xshell => "xshell",
            Self::FinalShell => "finalshell",
            Self::MobaXterm => "mobaxterm",
            Self::SecureCrt => "securecrt",
            Self::Tabby => "tabby",
            Self::WindTerm => "windterm",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::KunTerminal => "KunTerminal JSON",
            Self::OpenSsh => "OpenSSH config",
            Self::Termius => "Termius JSON",
            Self::Xshell => "Xshell .xsh",
            Self::FinalShell => "FinalShell JSON",
            Self::MobaXterm => "MobaXterm INI",
            Self::SecureCrt => "SecureCRT Sessions",
            Self::Tabby => "Tabby YAML",
            Self::WindTerm => "WindTerm",
        }
    }

    pub fn tag(self) -> &'static str {
        match self {
            Self::KunTerminal => "完整",
            Self::OpenSsh => "标准",
            _ => "实验",
        }
    }

    pub fn output_kind(self) -> &'static str {
        match self {
            Self::KunTerminal | Self::Termius => "JSON 文件",
            Self::OpenSsh => "config 文件",
            Self::Xshell | Self::FinalShell | Self::SecureCrt | Self::WindTerm => "会话目录",
            Self::MobaXterm => "INI 文件",
            Self::Tabby => "YAML 文件",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::KunTerminal => {
                "完整保留连接、分组与跳板关系，可在另一台 KunTerminal 上重新导入。"
            }
            Self::OpenSsh => {
                "生成单个 config 文件，含 Host / HostName / User / Port / ProxyJump；分组不写入，也不会改动 ~/.ssh/config。"
            }
            Self::Termius => {
                "按 Termius 导出 JSON 结构生成，可在 Termius 中导入（需按其版本验证）。"
            }
            Self::Xshell => {
                "生成 .xsh 会话目录，可复制到 Xshell 的 Sessions 目录（需按其版本验证）。"
            }
            Self::FinalShell => "生成 conn/*.json 会话目录，可复制到 FinalShell 数据目录。",
            Self::MobaXterm => "生成 MobaXterm.ini 的 [Bookmarks] 片段；合并前请先备份原文件。",
            Self::SecureCrt => {
                "生成 Sessions/*.ini 会话目录，可复制到 SecureCRT 的 Sessions 目录。"
            }
            Self::Tabby => "生成 Tabby 的 profiles 配置片段（YAML），需合并到 config.yaml。",
            Self::WindTerm => "生成 WindTerm 会话配置目录，需按其版本验证。",
        }
    }

    pub fn loss_summary(self) -> Option<&'static str> {
        match self {
            Self::KunTerminal => None,
            Self::OpenSsh => {
                Some("无法写入：分组名、共享转发规则、默认跳板机设置；跳板关系转为 ProxyJump。")
            }
            Self::Termius => Some("无法写入：共享转发规则与部分分组设置。"),
            Self::Xshell => Some("无法写入：密码、私钥口令及部分高级选项。"),
            Self::FinalShell => Some("无法写入：共享转发规则与部分高级选项。"),
            Self::MobaXterm => Some("无法写入：共享转发规则与部分分组设置。"),
            Self::SecureCrt => Some("无法写入：共享转发规则与部分高级选项。"),
            Self::Tabby => Some("无法写入：共享转发规则。"),
            Self::WindTerm => Some("无法写入：共享转发规则与部分高级选项。"),
        }
    }

    pub fn is_directory(self) -> bool {
        matches!(
            self,
            Self::Xshell | Self::FinalShell | Self::SecureCrt | Self::WindTerm
        )
    }

    pub fn relative_name(self) -> &'static str {
        match self {
            Self::KunTerminal => "KunTerminal-connections.json",
            Self::OpenSsh => "KunTerminal-openssh-config",
            Self::Termius => "KunTerminal-termius.json",
            Self::Xshell => "KunTerminal-xshell",
            Self::FinalShell => "KunTerminal-finalshell",
            Self::MobaXterm => "KunTerminal-mobaxterm.ini",
            Self::SecureCrt => "KunTerminal-securecrt",
            Self::Tabby => "KunTerminal-tabby.yaml",
            Self::WindTerm => "KunTerminal-windterm",
        }
    }
}

pub fn default_export_path(format: ExportFormat) -> PathBuf {
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(format.relative_name())
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ExportScopeStats {
    pub connections: usize,
    pub groups: usize,
    pub jumps: usize,
}

pub fn export_scope_stats(connections: &[Connection], group: Option<&str>) -> ExportScopeStats {
    let group = group.map(str::trim).filter(|g| !g.is_empty());
    let mut group_names = BTreeSet::new();
    let mut stats = ExportScopeStats::default();
    for conn in connections.iter().filter(|conn| !conn.demo) {
        if let Some(group) = group
            && conn.group.trim() != group
        {
            continue;
        }
        stats.connections += 1;
        if !conn.group.trim().is_empty() {
            group_names.insert(conn.group.trim().to_owned());
        }
        if conn.jump_mode == JumpHostMode::Custom && !conn.jump_host_id.trim().is_empty() {
            stats.jumps += 1;
        }
    }
    stats.groups = group_names.len();
    stats
}

#[derive(Serialize, Deserialize)]
struct ExportFile {
    format: String,
    version: u32,
    #[serde(default)]
    groups: Vec<String>,
    #[serde(default)]
    connections: Vec<Connection>,
}

fn clean_for_export(conn: &Connection) -> Connection {
    let mut conn = conn.clone();
    conn.password.clear();
    conn.passphrase.clear();
    conn.login_command_id.clear();
    conn.last_connected.clear();
    conn.status.clear();
    conn.demo = false;
    conn.mcp_allowed = false;
    conn.mcp_policy = None;
    conn.imported_from.clear();
    conn.needs_credentials = false;
    conn
}

pub fn export_connections(connections: &[Connection], groups: &[String]) -> String {
    let file = ExportFile {
        format: EXPORT_FORMAT.into(),
        version: EXPORT_VERSION,
        groups: groups.to_vec(),
        connections: connections
            .iter()
            .filter(|conn| !conn.demo)
            .map(clean_for_export)
            .collect(),
    };
    let mut text = serde_json::to_string_pretty(&file).unwrap_or_default();
    text.push('\n');
    text
}

pub fn expand_path(raw: &str) -> PathBuf {
    let raw = raw.trim();
    if raw == "~" {
        return dirs::home_dir().unwrap_or_else(|| PathBuf::from(raw));
    }
    if let Some(rest) = raw.strip_prefix("~/")
        && let Some(home) = dirs::home_dir()
    {
        return home.join(rest);
    }
    PathBuf::from(raw)
}

pub fn export_connections_to_path(
    path: &Path,
    connections: &[Connection],
    groups: &[String],
) -> Result<usize, CoreError> {
    if path.as_os_str().is_empty() {
        return Err(CoreError::Validation("请填写导出文件路径".into()));
    }
    if path.exists() {
        let existing = fs::read_to_string(path).unwrap_or_default();
        let ours = serde_json::from_str::<Value>(&existing)
            .ok()
            .and_then(|value| {
                value
                    .get("format")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .is_some_and(|format| format == EXPORT_FORMAT);
        if !ours {
            return Err(CoreError::Validation(
                "目标文件已存在且不是 KunTerminal 导出文件，请更换路径。".into(),
            ));
        }
    }
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)
            .map_err(|err| CoreError::Internal(format!("创建导出目录失败: {err}")))?;
    }
    let text = export_connections(connections, groups);
    fs::write(path, text).map_err(|err| CoreError::Internal(format!("写入导出文件失败: {err}")))?;
    Ok(connections.iter().filter(|conn| !conn.demo).count())
}

/// Export connections in a specific format. Third-party files are always
/// written to a fresh path; credentials are never included.
pub fn export_connections_as(
    format: ExportFormat,
    path: &Path,
    connections: &[Connection],
    groups: &[String],
    scope_group: Option<&str>,
) -> Result<usize, CoreError> {
    if path.as_os_str().is_empty() {
        return Err(CoreError::Validation("请填写导出路径".into()));
    }
    let scope_group = scope_group.map(str::trim).filter(|g| !g.is_empty());
    let in_scope = |conn: &Connection| scope_group.is_none_or(|group| conn.group.trim() == group);
    let mut included: BTreeSet<String> = connections
        .iter()
        .filter(|conn| !conn.demo && in_scope(conn))
        .map(|conn| conn.id.clone())
        .collect();
    let mut pending: Vec<String> = connections
        .iter()
        .filter(|conn| !conn.demo && in_scope(conn) && conn.jump_mode == JumpHostMode::Custom)
        .map(|conn| conn.jump_host_id.clone())
        .collect();
    while let Some(id) = pending.pop() {
        if id.trim().is_empty() || !included.insert(id.clone()) {
            continue;
        }
        match connections.iter().find(|conn| !conn.demo && conn.id == id) {
            Some(jump) => {
                if jump.jump_mode == JumpHostMode::Custom {
                    pending.push(jump.jump_host_id.clone());
                }
            }
            None => {
                included.remove(&id);
            }
        }
    }
    let filtered: Vec<Connection> = connections
        .iter()
        .filter(|conn| !conn.demo && included.contains(&conn.id))
        .cloned()
        .collect();
    if filtered.is_empty() {
        return Err(CoreError::Validation("没有可导出的连接".into()));
    }
    if format == ExportFormat::KunTerminal {
        let mut export_groups = groups.to_vec();
        if scope_group.is_some() {
            export_groups.retain(|group| {
                filtered
                    .iter()
                    .any(|conn| conn.group.trim() == group.trim())
            });
        }
        return export_connections_to_path(path, &filtered, &export_groups);
    }
    if path.exists() {
        return Err(CoreError::Validation(
            "目标路径已存在，请更换路径以保留现有文件。".into(),
        ));
    }
    match format {
        ExportFormat::OpenSsh => {
            write_text_file(path, &open_ssh_config_text(&filtered))?;
        }
        ExportFormat::Termius => {
            write_text_file(path, &termius_json_text(&filtered))?;
        }
        ExportFormat::MobaXterm => {
            write_text_file(path, &mobaxterm_ini_text(&filtered))?;
        }
        ExportFormat::Tabby => {
            write_text_file(path, &tabby_yaml_text(&filtered))?;
        }
        ExportFormat::Xshell => {
            write_directory_sessions(path, &xshell_session_files(&filtered))?;
        }
        ExportFormat::FinalShell => {
            write_directory_sessions(path, &json_session_files(&filtered, "conn"))?;
        }
        ExportFormat::SecureCrt => {
            write_directory_sessions(path, &securecrt_session_files(&filtered))?;
        }
        ExportFormat::WindTerm => {
            write_directory_sessions(path, &json_session_files(&filtered, "sessions"))?;
        }
        ExportFormat::KunTerminal => unreachable!(),
    }
    Ok(filtered.len())
}

fn write_text_file(path: &Path, text: &str) -> Result<(), CoreError> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)
            .map_err(|err| CoreError::Internal(format!("创建导出目录失败: {err}")))?;
    }
    fs::write(path, text).map_err(|err| CoreError::Internal(format!("写入导出文件失败: {err}")))
}

fn write_directory_sessions(root: &Path, files: &[(PathBuf, String)]) -> Result<(), CoreError> {
    fs::create_dir_all(root)
        .map_err(|err| CoreError::Internal(format!("创建导出目录失败: {err}")))?;
    for (relative, text) in files {
        let target = root.join(relative);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)
                .map_err(|err| CoreError::Internal(format!("创建导出目录失败: {err}")))?;
        }
        fs::write(&target, text)
            .map_err(|err| CoreError::Internal(format!("写入导出文件失败: {err}")))?;
    }
    Ok(())
}

fn sanitize_stem(name: &str, fallback: &str) -> String {
    let mut out = String::new();
    for ch in name.trim().chars() {
        if ch.is_alphanumeric() || matches!(ch, '-' | '_' | '.') {
            out.push(ch);
        } else if ch.is_whitespace() {
            out.push('-');
        } else {
            out.push('_');
        }
    }
    let out = out
        .trim_matches(|c| c == '.' || c == '-' || c == '_')
        .to_owned();
    if out.is_empty() {
        fallback.to_owned()
    } else {
        out
    }
}

fn unique_name(base: &str, used: &mut BTreeSet<String>) -> String {
    if used.insert(base.to_owned()) {
        return base.to_owned();
    }
    let mut i = 2;
    loop {
        let candidate = format!("{base}-{i}");
        if used.insert(candidate.clone()) {
            return candidate;
        }
        i += 1;
    }
}

fn ssh_alias(conn: &Connection, used: &mut BTreeSet<String>) -> String {
    let base = sanitize_stem(
        if conn.name.trim().is_empty() {
            &conn.host
        } else {
            &conn.name
        },
        "host",
    );
    unique_name(&base, used)
}

fn open_ssh_config_text(connections: &[Connection]) -> String {
    let mut aliases: HashMap<String, String> = HashMap::new();
    let mut used = BTreeSet::new();
    for conn in connections {
        aliases.insert(conn.id.clone(), ssh_alias(conn, &mut used));
    }
    let mut out = String::from("# KunTerminal exported OpenSSH config\n");
    for conn in connections {
        let alias = aliases
            .get(&conn.id)
            .cloned()
            .unwrap_or_else(|| conn.host.clone());
        out.push_str(&format!("\nHost {alias}\n"));
        if !conn.group.trim().is_empty() {
            out.push_str(&format!("    # group: {}\n", conn.group.trim()));
        }
        out.push_str(&format!("    HostName {}\n", conn.host.trim()));
        if conn.port > 0 && conn.port != 22 {
            out.push_str(&format!("    Port {}\n", conn.port));
        }
        if !conn.username.trim().is_empty() {
            out.push_str(&format!("    User {}\n", conn.username.trim()));
        }
        if !conn.private_key_path.trim().is_empty() {
            out.push_str(&format!(
                "    IdentityFile {}\n",
                conn.private_key_path.trim()
            ));
        }
        if conn.jump_mode == JumpHostMode::Custom
            && let Some(jump) = aliases.get(&conn.jump_host_id)
        {
            out.push_str(&format!("    ProxyJump {jump}\n"));
        }
    }
    out
}

fn termius_json_text(connections: &[Connection]) -> String {
    let hosts: Vec<Value> = connections
        .iter()
        .map(|conn| {
            let mut host = serde_json::json!({
                "label": conn.name.trim(),
                "address": conn.host.trim(),
                "port": conn.port,
                "username": conn.username.trim(),
            });
            if !conn.group.trim().is_empty() {
                host["group"] = Value::String(conn.group.trim().to_owned());
            }
            if !conn.private_key_path.trim().is_empty() {
                host["identity"] = Value::String(conn.private_key_path.trim().to_owned());
            }
            host
        })
        .collect();
    let mut text =
        serde_json::to_string_pretty(&serde_json::json!({ "hosts": hosts })).unwrap_or_default();
    text.push('\n');
    text
}

fn mobaxterm_ini_text(connections: &[Connection]) -> String {
    let mut out = String::from("[Bookmarks]\n");
    let mut used = BTreeSet::new();
    for conn in connections {
        let name = unique_name(
            &sanitize_stem(
                if conn.name.trim().is_empty() {
                    &conn.host
                } else {
                    &conn.name
                },
                "host",
            ),
            &mut used,
        )
        .replace('=', " ");
        let user = conn.username.trim();
        let host = conn.host.trim();
        let port = if conn.port > 0 { conn.port } else { 22 };
        if user.is_empty() {
            out.push_str(&format!("{name}={host}:{port}\n"));
        } else {
            out.push_str(&format!("{name}={user}@{host}:{port}\n"));
        }
    }
    out
}

fn xshell_session_files(connections: &[Connection]) -> Vec<(PathBuf, String)> {
    let mut used = BTreeSet::new();
    connections
        .iter()
        .map(|conn| {
            let stem = unique_name(
                &sanitize_stem(
                    if conn.name.trim().is_empty() {
                        &conn.host
                    } else {
                        &conn.name
                    },
                    "host",
                ),
                &mut used,
            );
            let mut text = format!(
                "[CONNECTION]\nProtocol={}\nHost={}\nPort={}\n",
                if conn.protocol.eq_ignore_ascii_case("ftp") {
                    "FTP"
                } else {
                    "SSH"
                },
                conn.host.trim(),
                conn.port
            );
            if !conn.username.trim().is_empty() || !conn.private_key_path.trim().is_empty() {
                text.push_str("\n[CONNECTION:AUTHENTICATION]\n");
                if !conn.username.trim().is_empty() {
                    text.push_str(&format!("UserName={}\n", conn.username.trim()));
                }
                if !conn.private_key_path.trim().is_empty() {
                    text.push_str(&format!("UserKey={}\n", conn.private_key_path.trim()));
                }
            }
            (PathBuf::from(format!("{stem}.xsh")), text)
        })
        .collect()
}

fn json_session_files(connections: &[Connection], folder: &str) -> Vec<(PathBuf, String)> {
    let mut used = BTreeSet::new();
    connections
        .iter()
        .map(|conn| {
            let stem = unique_name(
                &sanitize_stem(
                    if conn.name.trim().is_empty() {
                        &conn.host
                    } else {
                        &conn.name
                    },
                    "host",
                ),
                &mut used,
            );
            let mut value = serde_json::json!({
                "name": conn.name.trim(),
                "host": conn.host.trim(),
                "port": conn.port,
                "user": conn.username.trim(),
                "group": conn.group.trim(),
            });
            if !conn.private_key_path.trim().is_empty() {
                value["privateKeyPath"] = Value::String(conn.private_key_path.trim().to_owned());
            }
            let mut text = serde_json::to_string_pretty(&value).unwrap_or_default();
            text.push('\n');
            (PathBuf::from(folder).join(format!("{stem}.json")), text)
        })
        .collect()
}

fn securecrt_session_files(connections: &[Connection]) -> Vec<(PathBuf, String)> {
    let mut used = BTreeSet::new();
    connections
        .iter()
        .map(|conn| {
            let stem = unique_name(
                &sanitize_stem(
                    if conn.name.trim().is_empty() {
                        &conn.host
                    } else {
                        &conn.name
                    },
                    "host",
                ),
                &mut used,
            );
            let mut text = format!(
                "Hostname={}\nUsername={}\nPort={}\nProtocol={}\n",
                conn.host.trim(),
                conn.username.trim(),
                conn.port,
                if conn.protocol.eq_ignore_ascii_case("ftp") {
                    "FTP"
                } else {
                    "SSH"
                }
            );
            if !conn.private_key_path.trim().is_empty() {
                text.push_str(&format!("IdentityFile={}\n", conn.private_key_path.trim()));
            }
            if !conn.group.trim().is_empty() {
                text.push_str(&format!("Group={}\n", conn.group.trim()));
            }
            (PathBuf::from(format!("{stem}.ini")), text)
        })
        .collect()
}

fn tabby_yaml_text(connections: &[Connection]) -> String {
    let mut out = String::from("profiles:\n");
    for conn in connections {
        let quoted = |s: &str| serde_json::to_string(s).unwrap_or_else(|_| "".to_owned());
        out.push_str(&format!("  - name: {}\n", quoted(conn.name.trim())));
        out.push_str("    type: ssh\n");
        out.push_str("    options:\n");
        out.push_str(&format!("      host: {}\n", quoted(conn.host.trim())));
        out.push_str(&format!("      port: {}\n", conn.port));
        out.push_str(&format!("      user: {}\n", quoted(conn.username.trim())));
        if !conn.group.trim().is_empty() {
            out.push_str(&format!("      group: {}\n", quoted(conn.group.trim())));
        }
        if !conn.private_key_path.trim().is_empty() {
            out.push_str(&format!(
                "      identity: {}\n",
                quoted(conn.private_key_path.trim())
            ));
        }
    }
    out
}

pub fn import_connections_from_path(path: &Path) -> Result<ConnectionImport, CoreError> {
    if !path.exists() {
        return Err(CoreError::Validation(format!(
            "找不到导入路径: {}",
            path.display()
        )));
    }
    if path.is_dir() {
        return import_connections_from_dir(path);
    }
    let bytes =
        fs::read(path).map_err(|err| CoreError::Internal(format!("读取导入文件失败: {err}")))?;
    let ext = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if ext == "xlsx" {
        return parse_xlsx_import(&bytes);
    }
    if ext == "csv" {
        let text = decode_text(&bytes);
        return parse_csv_import(&text);
    }
    if ext == "xls" {
        return Err(CoreError::Validation(
            "暂不支持旧版 .xls，请在 Excel 中另存为 .xlsx 或 .csv 后再导入。".into(),
        ));
    }
    let text = decode_text(&bytes);
    let name = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .map(str::to_owned);
    parse_import_named(&text, name.as_deref())
}

fn import_connections_from_dir(path: &Path) -> Result<ConnectionImport, CoreError> {
    let mut files = Vec::new();
    collect_files(path, &mut files);
    files.sort();
    let xsh: Vec<_> = files
        .iter()
        .filter(|file| {
            file.extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("xsh"))
        })
        .collect();
    if !xsh.is_empty() {
        let mut out = ConnectionImport::default();
        let mut seen = BTreeSet::new();
        for file in xsh {
            let bytes = fs::read(file)
                .map_err(|err| CoreError::Internal(format!("读取 Xshell 会话失败: {err}")))?;
            let text = decode_text(&bytes);
            let name = file
                .file_stem()
                .and_then(|stem| stem.to_str())
                .map(str::to_owned);
            match parse_xshell_session(&text, name.as_deref()) {
                Some(conn) => {
                    if !push_unique(&mut out, conn, &mut seen) {
                        out.skipped += 1;
                    }
                }
                None => {
                    out.skipped += 1;
                    out.issues.push(ImportIssue {
                        name: name.clone().unwrap_or_else(|| file.display().to_string()),
                        reason: "无法解析会话或缺少主机地址".into(),
                    });
                }
            }
        }
        if out.connections.is_empty() {
            return Err(CoreError::Validation(
                "目录中的 Xshell 会话中没有可导入的 SSH 连接".into(),
            ));
        }
        return Ok(finalize_import(out));
    }
    for name in ["config", "ssh_config"] {
        let candidate = path.join(name);
        if candidate.is_file() {
            return import_connections_from_path(&candidate);
        }
    }
    let json_files: Vec<&PathBuf> = files
        .iter()
        .filter(|file| {
            file.extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
        })
        .collect();
    if !json_files.is_empty() {
        let out = parse_json_session_files(&json_files);
        if !out.connections.is_empty() {
            return Ok(finalize_import(out));
        }
    }
    let ini_files: Vec<&PathBuf> = files
        .iter()
        .filter(|file| {
            file.extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("ini"))
        })
        .collect();
    if !ini_files.is_empty() {
        let mut out = ConnectionImport::default();
        let mut seen = BTreeSet::new();
        for file in ini_files {
            let Ok(bytes) = fs::read(file) else { continue };
            let text = decode_text(&bytes);
            let name = file.file_stem().and_then(|s| s.to_str()).map(str::to_owned);
            if let Some(conn) = parse_ini_session(&text, name.as_deref()) {
                if !push_unique(&mut out, conn, &mut seen) {
                    out.skipped += 1;
                }
            } else {
                out.skipped += 1;
                out.issues.push(ImportIssue {
                    name: name.unwrap_or_else(|| file.display().to_string()),
                    reason: "缺少主机地址".into(),
                });
            }
        }
        if !out.connections.is_empty() {
            out.groups = collect_groups(&out.connections);
            return Ok(finalize_import(out));
        }
    }
    let yaml_file = files.iter().find(|file| {
        file.extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("yaml") || ext.eq_ignore_ascii_case("yml"))
    });
    if let Some(file) = yaml_file {
        let bytes = fs::read(file)
            .map_err(|err| CoreError::Internal(format!("读取 Tabby 配置失败: {err}")))?;
        let text = decode_text(&bytes);
        let out = parse_tabby_yaml(&text);
        if !out.connections.is_empty() {
            return Ok(finalize_import(out));
        }
    }
    Err(CoreError::Validation(
        "目录中未找到可导入的 Xshell、OpenSSH、FinalShell、SecureCRT、Tabby 或 WindTerm 数据"
            .into(),
    ))
}

fn collect_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if kind.is_dir() {
            collect_files(&path, out);
        } else if kind.is_file() && out.len() < 5000 {
            out.push(path);
        }
    }
}

fn decode_text(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xFF, 0xFE]) {
        return utf16(&bytes[2..], true);
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        return utf16(&bytes[2..], false);
    }
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    if bytes.len().is_multiple_of(2) && bytes.len() >= 4 {
        let zeros_even = bytes.iter().step_by(2).filter(|b| **b == 0).count();
        let zeros_odd = bytes.iter().skip(1).step_by(2).filter(|b| **b == 0).count();
        let half = bytes.len() / 2;
        if zeros_odd * 2 > half && zeros_even * 4 < half {
            return utf16(bytes, true);
        }
        if zeros_even * 2 > half && zeros_odd * 4 < half {
            return utf16(bytes, false);
        }
    }
    String::from_utf8_lossy(bytes).into_owned()
}

fn utf16(bytes: &[u8], little: bool) -> String {
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|chunk| {
            if little {
                u16::from_le_bytes([chunk[0], chunk[1]])
            } else {
                u16::from_be_bytes([chunk[0], chunk[1]])
            }
        })
        .collect();
    String::from_utf16_lossy(&units)
}

pub fn parse_import(text: &str) -> Result<ConnectionImport, CoreError> {
    parse_import_named(text, None)
}

fn parse_import_named(text: &str, file_name: Option<&str>) -> Result<ConnectionImport, CoreError> {
    let trimmed = text.trim_start_matches('\u{feff}').trim();
    if trimmed.is_empty() {
        return Err(CoreError::Validation("导入内容为空".into()));
    }
    if looks_like_xshell(trimmed) {
        let mut out = ConnectionImport::default();
        let mut seen = BTreeSet::new();
        let conn = parse_xshell_session(trimmed, file_name)
            .ok_or_else(|| CoreError::Validation("无法识别 Xshell 会话内容".into()))?;
        push_unique(&mut out, conn, &mut seen);
        Ok(finalize_import(out))
    } else if trimmed.starts_with('{')
        || (trimmed.starts_with('[') && trimmed[1..].trim_start().starts_with(['{', '"', '[', ']']))
    {
        parse_json_import(trimmed)
    } else if looks_like_mobaxterm(trimmed) {
        let mut out = parse_mobaxterm_ini(trimmed);
        out.groups = collect_groups(&out.connections);
        if out.connections.is_empty() {
            return Err(CoreError::Validation(
                "MobaXterm 配置中没有可导入的会话".into(),
            ));
        }
        Ok(finalize_import(out))
    } else if looks_like_tabby(trimmed) {
        let mut out = parse_tabby_yaml(trimmed);
        out.groups = collect_groups(&out.connections);
        if out.connections.is_empty() {
            return Err(CoreError::Validation("Tabby 配置中没有可导入的会话".into()));
        }
        Ok(finalize_import(out))
    } else if looks_like_securecrt(trimmed) {
        let mut out = ConnectionImport::default();
        let mut seen = BTreeSet::new();
        if let Some(conn) = parse_ini_session(trimmed, file_name) {
            push_unique(&mut out, conn, &mut seen);
        }
        if out.connections.is_empty() {
            return Err(CoreError::Validation(
                "SecureCRT 会话中没有可导入的连接".into(),
            ));
        }
        out.groups = collect_groups(&out.connections);
        Ok(finalize_import(out))
    } else {
        let mut out = parse_openssh_config(trimmed);
        if out.connections.is_empty() && out.skipped == 0 {
            return Err(CoreError::Validation(
                "无法识别导入格式，请选择 KunTerminal 导出 JSON、OpenSSH config、Xshell .xsh、CSV / Excel 或常见 SSH 客户端配置".into(),
            ));
        }
        out.groups = collect_groups(&out.connections);
        Ok(finalize_import(out))
    }
}

fn looks_like_mobaxterm(text: &str) -> bool {
    text.lines().any(|line| {
        line.trim()
            .trim_start_matches('[')
            .split(']')
            .next()
            .is_some_and(|s| s.trim().eq_ignore_ascii_case("bookmarks"))
            && line.trim().ends_with(']')
    })
}

fn looks_like_tabby(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower
        .lines()
        .any(|line| line.trim().starts_with("profiles:"))
        || (lower.contains("options:") && lower.contains("type: ssh"))
}

fn looks_like_securecrt(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    let has_host = lower.lines().any(|line| {
        let key = line.split_once('=').map(|(k, _)| k.trim()).unwrap_or("");
        key == "hostname" || key == "host"
    });
    let has_port_or_protocol = lower.lines().any(|line| {
        let key = line.split_once('=').map(|(k, _)| k.trim()).unwrap_or("");
        key == "protocol" || key == "port"
    });
    has_host && has_port_or_protocol && !lower.contains("[connection]")
}

fn parse_ini_session(text: &str, file_name: Option<&str>) -> Option<Connection> {
    let mut map: HashMap<String, String> = HashMap::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty()
            || line.starts_with('#')
            || line.starts_with(';')
            || line.starts_with('[')
        {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim().trim_matches('"').to_owned();
        if !value.is_empty() {
            map.entry(key).or_insert(value);
        }
    }
    let host = map.get("hostname").or_else(|| map.get("host")).cloned()?;
    let port = map
        .get("port")
        .and_then(|p| p.parse::<i32>().ok())
        .filter(|p| (1..=65535).contains(p))
        .unwrap_or(22);
    let username = map
        .get("username")
        .or_else(|| map.get("user"))
        .cloned()
        .filter(|u| !u.trim().is_empty())
        .unwrap_or_else(crate::ai::local_username);
    let identity = map
        .get("identityfile")
        .or_else(|| map.get("userkey"))
        .or_else(|| map.get("privatekey"))
        .or_else(|| map.get("privatekeypath"))
        .cloned();
    let protocol = map
        .get("protocol")
        .map(|p| p.to_ascii_lowercase())
        .map(|p| if p.contains("ftp") { "ftp" } else { "ssh" })
        .unwrap_or("ssh");
    let name = map
        .get("name")
        .cloned()
        .filter(|n| !n.trim().is_empty())
        .or_else(|| file_name.map(str::to_owned))
        .unwrap_or_else(|| host.clone());
    Some(Connection {
        id: String::new(),
        name,
        host,
        port,
        username,
        auth_type: if identity.is_some() {
            "key"
        } else {
            "password"
        }
        .into(),
        private_key_path: identity.unwrap_or_default(),
        protocol: protocol.into(),
        group: map.get("group").cloned().unwrap_or_default(),
        ..Connection::default()
    })
}

fn parse_mobaxterm_ini(text: &str) -> ConnectionImport {
    let mut out = ConnectionImport::default();
    let mut seen = BTreeSet::new();
    let mut in_bookmarks = false;
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            in_bookmarks = line[1..line.len() - 1]
                .trim()
                .eq_ignore_ascii_case("bookmarks");
            continue;
        }
        if !in_bookmarks {
            continue;
        }
        let Some((name, value)) = line.split_once('=') else {
            continue;
        };
        let name = name.trim();
        let value = value.trim();
        if name.is_empty() || value.is_empty() {
            continue;
        }
        let (user, rest) = match value.rsplit_once('@') {
            Some((user, rest)) => (Some(user.to_owned()), rest),
            None => (None, value),
        };
        let (host, port) = split_host_port(rest);
        let host = host.trim();
        if host.is_empty() {
            out.skipped += 1;
            out.issues.push(ImportIssue {
                name: name.to_owned(),
                reason: "缺少主机地址".into(),
            });
            continue;
        }
        let conn = Connection {
            id: String::new(),
            name: name.to_owned(),
            host: host.to_owned(),
            port: port.unwrap_or(22),
            username: user
                .filter(|u| !u.is_empty())
                .unwrap_or_else(crate::ai::local_username),
            auth_type: "password".into(),
            protocol: "ssh".into(),
            ..Connection::default()
        };
        if !push_unique(&mut out, conn, &mut seen) {
            out.skipped += 1;
        }
    }
    out
}

struct TabbyHost {
    name: String,
    host: String,
    port: i32,
    user: String,
    group: String,
    identity: String,
}

impl Default for TabbyHost {
    fn default() -> Self {
        Self {
            name: String::new(),
            host: String::new(),
            port: 22,
            user: String::new(),
            group: String::new(),
            identity: String::new(),
        }
    }
}

fn parse_tabby_yaml(text: &str) -> ConnectionImport {
    let mut out = ConnectionImport::default();
    let mut seen = BTreeSet::new();
    let mut current: Option<TabbyHost> = None;
    let finish = |host: TabbyHost, out: &mut ConnectionImport, seen: &mut BTreeSet<String>| {
        if host.host.trim().is_empty() {
            out.skipped += 1;
            out.issues.push(ImportIssue {
                name: if host.name.trim().is_empty() {
                    "未命名配置".into()
                } else {
                    host.name.clone()
                },
                reason: "缺少主机地址".into(),
            });
            return;
        }
        let conn = Connection {
            id: String::new(),
            name: if host.name.trim().is_empty() {
                host.host.clone()
            } else {
                host.name.clone()
            },
            host: host.host.clone(),
            port: if host.port > 0 { host.port } else { 22 },
            username: if host.user.trim().is_empty() {
                crate::ai::local_username()
            } else {
                host.user.clone()
            },
            auth_type: if host.identity.trim().is_empty() {
                "password".into()
            } else {
                "key".into()
            },
            private_key_path: host.identity.clone(),
            protocol: "ssh".into(),
            group: host.group.clone(),
            ..Connection::default()
        };
        if !push_unique(out, conn, seen) {
            out.skipped += 1;
        }
    };
    for raw in text.lines() {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let line = trimmed.strip_prefix("- ").unwrap_or(trimmed);
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim().trim_matches('"').trim_matches('\'').to_owned();
        if key == "name" || key == "label" {
            if let Some(prev) = current.take() {
                finish(prev, &mut out, &mut seen);
            }
            current = Some(TabbyHost {
                name: value,
                ..Default::default()
            });
            continue;
        }
        let Some(cur) = current.as_mut() else {
            continue;
        };
        match key.as_str() {
            "host" | "hostname" => cur.host = value,
            "port" => {
                cur.port = value
                    .parse::<i32>()
                    .ok()
                    .filter(|p| (1..=65535).contains(p))
                    .unwrap_or(22)
            }
            "user" | "username" => cur.user = value,
            "group" => cur.group = value,
            "identity" | "privatekey" | "privatekeypath" => cur.identity = value,
            _ => {}
        }
    }
    if let Some(prev) = current.take() {
        finish(prev, &mut out, &mut seen);
    }
    out
}

fn parse_json_session_files(files: &[&PathBuf]) -> ConnectionImport {
    let mut out = ConnectionImport::default();
    let mut seen = BTreeSet::new();
    for file in files {
        let Ok(bytes) = fs::read(file) else { continue };
        let text = decode_text(&bytes);
        let Ok(value) = serde_json::from_str::<Value>(&text) else {
            out.skipped += 1;
            out.issues.push(ImportIssue {
                name: file
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("?")
                    .to_owned(),
                reason: "JSON 解析失败".into(),
            });
            continue;
        };
        if let Some(hosts) = json_hosts(&value) {
            for host in hosts {
                match json_host_connection(host) {
                    Some(conn) => {
                        if !push_unique(&mut out, conn, &mut seen) {
                            out.skipped += 1;
                        }
                    }
                    None => {
                        out.skipped += 1;
                        out.issues.push(ImportIssue {
                            name: file
                                .file_stem()
                                .and_then(|s| s.to_str())
                                .unwrap_or("?")
                                .to_owned(),
                            reason: "缺少主机地址或格式无效".into(),
                        });
                    }
                }
            }
        } else if let Some(mut conn) = json_host_connection(&value) {
            if conn.name.trim().is_empty() {
                if let Some(stem) = file.file_stem().and_then(|s| s.to_str()) {
                    conn.name = stem.to_owned();
                }
            }
            if !push_unique(&mut out, conn, &mut seen) {
                out.skipped += 1;
            }
        } else {
            out.skipped += 1;
            out.issues.push(ImportIssue {
                name: file
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("?")
                    .to_owned(),
                reason: "缺少主机地址或格式无效".into(),
            });
        }
    }
    out.groups = collect_groups(&out.connections);
    out
}

fn collect_groups(connections: &[Connection]) -> Vec<String> {
    let mut groups = BTreeSet::new();
    for conn in connections {
        let group = conn.group.trim();
        if !group.is_empty() {
            groups.insert(group.to_owned());
        }
    }
    groups.into_iter().collect()
}

fn finalize_import(mut import: ConnectionImport) -> ConnectionImport {
    let ids: HashMap<String, String> = import
        .connections
        .iter()
        .filter(|conn| !conn.id.is_empty())
        .map(|conn| (conn.id.clone(), format!("conn-{}", Uuid::new_v4())))
        .collect();
    for conn in &mut import.connections {
        let old_id = std::mem::take(&mut conn.id);
        if let Some(new_id) = ids.get(&old_id) {
            conn.id = new_id.clone();
        } else {
            conn.id = format!("conn-{}", Uuid::new_v4());
        }
        if conn.jump_mode == JumpHostMode::Custom {
            if let Some(new_jump) = ids.get(&conn.jump_host_id) {
                conn.jump_host_id = new_jump.clone();
            } else {
                conn.jump_mode = JumpHostMode::Direct;
                conn.jump_host_id.clear();
            }
        }
        conn.password.clear();
        conn.passphrase.clear();
        conn.login_command_id.clear();
        conn.last_connected.clear();
        conn.status = "disconnected".into();
        conn.demo = false;
        conn.mcp_allowed = false;
        conn.mcp_policy = None;
        if conn.protocol.trim().is_empty() {
            conn.protocol = "ssh".into();
        }
        if conn.port <= 0 || conn.port > 65535 {
            conn.port = 22;
        }
        if conn.auth_type != "key" {
            conn.auth_type = "password".into();
        }
        if conn.username.trim().is_empty() {
            conn.username = crate::ai::local_username();
        }
        if conn.os_type.trim().is_empty() {
            conn.os_type = "auto".into();
        }
    }
    let mut groups: BTreeSet<String> = import.groups.into_iter().collect();
    for conn in &import.connections {
        if !conn.group.trim().is_empty() {
            groups.insert(conn.group.trim().to_owned());
        }
    }
    import.groups = groups.into_iter().collect();
    import
}

fn push_unique(out: &mut ConnectionImport, conn: Connection, seen: &mut BTreeSet<String>) -> bool {
    if conn.host.trim().is_empty() {
        return false;
    }
    let key = format!(
        "{}|{}|{}",
        conn.host.trim().to_lowercase(),
        conn.port,
        conn.username.trim().to_lowercase()
    );
    if !seen.insert(key) {
        return false;
    }
    out.connections.push(conn);
    true
}

// ---------------------------------------------------------------------------
// JSON: KunTerminal exports and Termius-style exports

fn parse_json_import(text: &str) -> Result<ConnectionImport, CoreError> {
    let value: Value = serde_json::from_str(text)
        .map_err(|err| CoreError::Validation(format!("JSON 解析失败: {err}")))?;
    if value
        .get("format")
        .and_then(Value::as_str)
        .is_some_and(|format| format == EXPORT_FORMAT)
    {
        let file: ExportFile = serde_json::from_value(value)
            .map_err(|err| CoreError::Validation(format!("KunTerminal 导出格式无效: {err}")))?;
        let total = file.connections.len();
        let mut out = ConnectionImport {
            connections: file.connections,
            groups: file.groups,
            skipped: 0,
            issues: Vec::new(),
        };
        out.connections.retain(|conn| !conn.host.trim().is_empty());
        out.skipped += total.saturating_sub(out.connections.len());
        out.groups.extend(collect_groups(&out.connections));
        out.groups.sort();
        out.groups.dedup();
        return Ok(finalize_import(out));
    }
    let hosts = json_hosts(&value)
        .ok_or_else(|| CoreError::Validation("JSON 中没有可识别的连接或 hosts 列表".into()))?;
    let mut out = ConnectionImport::default();
    let mut seen = BTreeSet::new();
    for host in hosts {
        match json_host_connection(host) {
            Some(conn) => {
                if !push_unique(&mut out, conn, &mut seen) {
                    out.skipped += 1;
                }
            }
            None => out.skipped += 1,
        }
    }
    if out.connections.is_empty() {
        return Err(CoreError::Validation("JSON 中没有可导入的连接".into()));
    }
    out.groups = collect_groups(&out.connections);
    Ok(finalize_import(out))
}

fn json_hosts(value: &Value) -> Option<&Vec<Value>> {
    match value {
        Value::Array(items) => Some(items),
        Value::Object(map) => {
            for key in ["hosts", "servers", "connections"] {
                if let Some(Value::Array(items)) = map.get(key) {
                    return Some(items);
                }
            }
            for key in ["data", "export", "vault"] {
                if let Some(nested) = map.get(key)
                    && let Some(items) = json_hosts(nested)
                {
                    return Some(items);
                }
            }
            None
        }
        _ => None,
    }
}

fn value_string(value: &Value, keys: &[&str]) -> Option<String> {
    let map = value.as_object()?;
    for key in keys {
        let Some(value) = map.get(*key) else {
            continue;
        };
        let text = match value {
            Value::String(text) => text.trim().to_owned(),
            Value::Number(number) => number.to_string(),
            _ => continue,
        };
        if !text.is_empty() {
            return Some(text);
        }
    }
    None
}

fn value_port(value: &Value) -> i32 {
    value
        .as_object()
        .and_then(|map| map.get("port"))
        .and_then(|port| match port {
            Value::Number(number) => number.as_i64(),
            Value::String(text) => text.trim().parse::<i64>().ok(),
            _ => None,
        })
        .filter(|port| (1..=65535).contains(port))
        .map(|port| port as i32)
        .unwrap_or(22)
}

fn json_host_connection(value: &Value) -> Option<Connection> {
    let host = value_string(
        value,
        &["address", "host", "hostname", "hostAddress", "ip", "server"],
    )?;
    let name =
        value_string(value, &["label", "name", "alias", "title"]).unwrap_or_else(|| host.clone());
    let username = value_string(value, &["username", "user", "userName", "loginName"])
        .unwrap_or_else(|| crate::ai::local_username());
    let group = value_string(value, &["group", "folder", "groupName"]).unwrap_or_default();
    let identity = value_string(
        value,
        &["identity", "identityPath", "privateKeyPath", "key"],
    );
    let auth_type = if identity.is_some() {
        "key"
    } else {
        "password"
    };
    Some(Connection {
        id: value_string(value, &["id", "uuid"]).unwrap_or_default(),
        name,
        host,
        port: value_port(value),
        username,
        auth_type: auth_type.into(),
        private_key_path: identity
            .filter(|path| path.starts_with('/') || path.starts_with('~') || path.contains('\\'))
            .unwrap_or_default(),
        protocol: "ssh".into(),
        group,
        ..Connection::default()
    })
}

// ---------------------------------------------------------------------------
// Xshell .xsh sessions

fn looks_like_xshell(text: &str) -> bool {
    text.lines().any(|line| {
        line.trim().eq_ignore_ascii_case("[CONNECTION]")
            || line.trim().to_ascii_lowercase().starts_with("[connection:")
    })
}

fn parse_xshell_session(text: &str, file_name: Option<&str>) -> Option<Connection> {
    let mut section = String::new();
    let mut values: HashMap<String, String> = HashMap::new();
    for line in text.lines() {
        let line = line.trim().trim_start_matches('\u{feff}');
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            section = line[1..line.len() - 1].trim().to_ascii_lowercase();
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim().to_owned();
        if value.is_empty() {
            continue;
        }
        let scoped = format!("{section}.{key}");
        values.entry(scoped).or_insert(value);
    }
    let get = |section: &str, keys: &[&str]| -> Option<String> {
        keys.iter().find_map(|key| {
            values
                .get(&format!("{section}.{}", key.to_lowercase()))
                .cloned()
        })
    };
    let host = get(
        "connection",
        &["host", "hostname", "hostnameorip", "address"],
    )?;
    let protocol = get("connection", &["protocol"])
        .unwrap_or_else(|| "SSH".into())
        .to_ascii_lowercase();
    let protocol = if protocol.contains("ftp") {
        "ftp"
    } else {
        "ssh"
    };
    let port = get("connection", &["port"])
        .and_then(|port| port.parse::<i32>().ok())
        .filter(|port| (1..=65535).contains(port))
        .unwrap_or(if protocol == "ftp" { 21 } else { 22 });
    let username = get(
        "connection:authentication",
        &["username", "user", "loginusername"],
    )
    .or_else(|| get("connection", &["username", "user"]))
    .unwrap_or_else(|| crate::ai::local_username());
    let identity = get(
        "connection:authentication",
        &["userkey", "identityfile", "privatekey", "keyfile"],
    );
    let name = file_name
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| host.clone());
    Some(Connection {
        id: String::new(),
        name,
        host,
        port,
        username,
        auth_type: if identity.is_some() {
            "key"
        } else {
            "password"
        }
        .into(),
        private_key_path: identity.unwrap_or_default(),
        protocol: protocol.into(),
        ..Connection::default()
    })
}

// ---------------------------------------------------------------------------
// OpenSSH config

#[derive(Default)]
struct OpenSshHost {
    alias: String,
    skip: bool,
    hostname: Option<String>,
    user: Option<String>,
    port: Option<i32>,
    identity: Option<String>,
    proxy_jump: Option<String>,
}

fn finish_open_ssh_block(
    current: &mut Option<OpenSshHost>,
    hosts: &mut Vec<OpenSshHost>,
    skipped: &mut usize,
) {
    let Some(host) = current.take() else {
        return;
    };
    if host.skip || host.alias.is_empty() {
        *skipped += 1;
    } else {
        hosts.push(host);
    }
}

fn parse_openssh_config(text: &str) -> ConnectionImport {
    let mut hosts: Vec<OpenSshHost> = Vec::new();
    let mut current: Option<OpenSshHost> = None;
    let mut skipped_blocks = 0usize;
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut tokens = split_ssh_tokens(line);
        if tokens.is_empty() {
            continue;
        }
        if let Some((keyword, value)) = tokens[0].split_once('=') {
            let keyword = keyword.to_owned();
            let value = value.to_owned();
            tokens[0] = keyword;
            tokens.insert(1, value);
        }
        let keyword = tokens[0].to_ascii_lowercase();
        let args = &tokens[1..];
        match keyword.as_str() {
            "host" => {
                finish_open_ssh_block(&mut current, &mut hosts, &mut skipped_blocks);
                let patterns: Vec<&str> = args.iter().map(String::as_str).collect();
                let concrete: Vec<&str> = patterns
                    .iter()
                    .copied()
                    .filter(|pattern| {
                        !pattern.is_empty()
                            && !pattern.contains('*')
                            && !pattern.contains('?')
                            && !pattern.starts_with('!')
                    })
                    .collect();
                current = Some(OpenSshHost {
                    alias: concrete.first().copied().unwrap_or_default().to_owned(),
                    skip: concrete.is_empty() || concrete.len() != patterns.len(),
                    ..OpenSshHost::default()
                });
            }
            "match" => {
                finish_open_ssh_block(&mut current, &mut hosts, &mut skipped_blocks);
                current = Some(OpenSshHost {
                    skip: true,
                    ..OpenSshHost::default()
                });
            }
            "hostname" | "user" | "port" | "identityfile" | "proxyjump" => {
                let Some(host) = current.as_mut() else {
                    continue;
                };
                if host.skip {
                    continue;
                }
                let value = args.join(" ");
                match keyword.as_str() {
                    "hostname" if host.hostname.is_none() => host.hostname = Some(value),
                    "user" if host.user.is_none() => host.user = Some(value),
                    "port" if host.port.is_none() => {
                        host.port = value
                            .parse::<i32>()
                            .ok()
                            .filter(|p| (1..=65535).contains(p));
                    }
                    "identityfile" if host.identity.is_none() => host.identity = Some(value),
                    "proxyjump" if host.proxy_jump.is_none() => host.proxy_jump = Some(value),
                    _ => {}
                }
            }
            _ => {}
        }
    }
    finish_open_ssh_block(&mut current, &mut hosts, &mut skipped_blocks);
    let mut import = ConnectionImport {
        skipped: skipped_blocks,
        ..ConnectionImport::default()
    };
    let mut by_alias: HashMap<String, usize> = HashMap::new();
    for (index, host) in hosts.iter().enumerate() {
        let username = host
            .user
            .clone()
            .filter(|user| !user.trim().is_empty())
            .unwrap_or_else(|| crate::ai::local_username());
        let hostname = host.hostname.clone().unwrap_or_else(|| host.alias.clone());
        let private_key_path = host
            .identity
            .as_deref()
            .map(|path| expand_ssh_tokens(path, &hostname, &username))
            .unwrap_or_default();
        let conn = Connection {
            id: format!("openssh-{index}"),
            name: host.alias.clone(),
            host: hostname,
            port: host.port.unwrap_or(22),
            username,
            auth_type: if private_key_path.is_empty() {
                "password".into()
            } else {
                "key".into()
            },
            private_key_path,
            protocol: "ssh".into(),
            ..Connection::default()
        };
        by_alias.insert(host.alias.to_lowercase(), import.connections.len());
        import.connections.push(conn);
    }
    for (index, host) in hosts.iter().enumerate() {
        let Some(raw) = host.proxy_jump.as_deref() else {
            continue;
        };
        let raw = raw.trim();
        if raw.is_empty() || raw.eq_ignore_ascii_case("none") {
            continue;
        }
        let mut previous: Option<String> = None;
        for hop in raw.split(',').map(str::trim).filter(|hop| !hop.is_empty()) {
            let hop_id = resolve_openssh_hop(hop, &hosts, &by_alias, &mut import, index);
            let Some(hop_id) = hop_id else {
                previous = None;
                break;
            };
            if let Some(previous_id) = &previous
                && let Some(existing) = import.connections.iter_mut().find(|c| c.id == hop_id)
            {
                existing.jump_mode = JumpHostMode::Custom;
                existing.jump_host_id = previous_id.clone();
            }
            previous = Some(hop_id);
        }
        if let Some(last) = previous
            && let Some(target) = import.connections.get_mut(index)
        {
            target.jump_mode = JumpHostMode::Custom;
            target.jump_host_id = last;
        }
    }
    import
}

fn resolve_openssh_hop(
    hop: &str,
    hosts: &[OpenSshHost],
    by_alias: &HashMap<String, usize>,
    import: &mut ConnectionImport,
    current: usize,
) -> Option<String> {
    let (user, host_port) = hop
        .split_once('@')
        .map(|(user, host)| (Some(user), host))
        .unwrap_or((None, hop));
    let (host, port) = split_host_port(host_port);
    if let Some(index) = by_alias.get(&hop.to_lowercase()).copied()
        && index != current
    {
        return Some(import.connections.get(index)?.id.clone());
    }
    if let Some(index) = by_alias.get(&host.to_lowercase()).copied()
        && index != current
    {
        return Some(import.connections.get(index)?.id.clone());
    }
    if hosts.iter().any(|h| h.alias.eq_ignore_ascii_case(host)) {
        return None;
    }
    let port = port.unwrap_or(22);
    let username = user
        .map(str::to_owned)
        .unwrap_or_else(|| crate::ai::local_username());
    if let Some(existing) = import.connections.iter().find(|conn| {
        conn.id.starts_with("openssh-hop-")
            && conn.host.eq_ignore_ascii_case(host)
            && conn.port == port
            && conn.username.eq_ignore_ascii_case(&username)
    }) {
        return Some(existing.id.clone());
    }
    let id = format!("openssh-hop-{}", Uuid::new_v4());
    import.connections.push(Connection {
        id: id.clone(),
        name: host.to_owned(),
        host: host.to_owned(),
        port,
        username,
        auth_type: "password".into(),
        protocol: "ssh".into(),
        ..Connection::default()
    });
    Some(id)
}

fn split_host_port(raw: &str) -> (&str, Option<i32>) {
    if let Some(rest) = raw.strip_prefix('[')
        && let Some((host, tail)) = rest.split_once(']')
    {
        let port = tail
            .strip_prefix(':')
            .and_then(|port| port.parse::<i32>().ok())
            .filter(|port| (1..=65535).contains(port));
        return (host, port);
    }
    if let Some((host, port)) = raw.rsplit_once(':') {
        let parsed = port.parse::<i32>().ok().filter(|p| (1..=65535).contains(p));
        if let Some(parsed) = parsed {
            return (host, Some(parsed));
        }
    }
    (raw, None)
}

fn expand_ssh_tokens(path: &str, host: &str, user: &str) -> String {
    path.replace("%h", host).replace("%r", user).replace(
        "%d",
        &dirs::home_dir().unwrap_or_default().to_string_lossy(),
    )
}

fn split_ssh_tokens(line: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    for ch in line.chars() {
        match quote {
            Some(q) if ch == q => quote = None,
            Some(_) => current.push(ch),
            None if ch == '"' || ch == '\'' => quote = Some(ch),
            None if ch == '#' => break,
            None if ch.is_whitespace() => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
            }
            None => current.push(ch),
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

// ---------------------------------------------------------------------------
// CSV / Excel (XLSX) tabular import + template

pub const CSV_TEMPLATE_FILENAME: &str = "KunTerminal-connections-template.csv";
pub const CSV_TEMPLATE_HEADERS: [&str; 8] = [
    "name",
    "host",
    "port",
    "username",
    "auth_type",
    "private_key_path",
    "group",
    "jump_host",
];

pub fn connections_csv_template() -> String {
    let row = |cells: &[&str]| {
        cells
            .iter()
            .map(|cell| (*cell).to_owned())
            .collect::<Vec<String>>()
    };
    let rows = [
        CSV_TEMPLATE_HEADERS
            .iter()
            .map(|cell| (*cell).to_owned())
            .collect::<Vec<String>>(),
        row(&[
            "生产环境-Web-01",
            "10.0.0.12",
            "22",
            "root",
            "password",
            "",
            "生产",
            "",
        ]),
        row(&[
            "生产环境-DB-01",
            "10.0.0.21",
            "22",
            "ops",
            "key",
            "~/.ssh/id_ed25519",
            "生产",
            "",
        ]),
        row(&[
            "测试环境-网关",
            "192.168.1.4",
            "22",
            "dev",
            "key",
            "~/.ssh/id_ed25519",
            "测试",
            "",
        ]),
        row(&[
            "旧跳板机",
            "172.16.0.9",
            "22",
            "admin",
            "password",
            "",
            "默认",
            "",
        ]),
        row(&[
            "生产环境-缓存",
            "10.0.0.31",
            "22",
            "ops",
            "password",
            "",
            "生产",
            "旧跳板机",
        ]),
    ];
    let mut out = String::from("\u{feff}");
    for row in rows {
        out.push_str(
            &row.iter()
                .map(|cell| format!("\"{}\"", cell.replace('"', "\"\"")))
                .collect::<Vec<_>>()
                .join(","),
        );
        out.push_str("\r\n");
    }
    out
}

/// Pick the first unused CSV template path so an edited download is never overwritten.
fn next_template_path(dir: &Path) -> PathBuf {
    let mut path = dir.join(CSV_TEMPLATE_FILENAME);
    let mut suffix = 2;
    while path.exists() {
        path = dir.join(format!(
            "KunTerminal-connections-template-{suffix}.csv"
        ));
        suffix += 1;
    }
    path
}

/// Write the CSV template into the user's Downloads directory (or home).
pub fn write_connections_template() -> Result<PathBuf, CoreError> {
    let dir = dirs::download_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("."));
    fs::create_dir_all(&dir)
        .map_err(|err| CoreError::Internal(format!("创建模板目录失败: {err}")))?;
    let path = next_template_path(&dir);
    fs::write(&path, connections_csv_template())
        .map_err(|err| CoreError::Internal(format!("写入导入模板失败: {err}")))?;
    Ok(path)
}

fn parse_csv_import(text: &str) -> Result<ConnectionImport, CoreError> {
    let rows = parse_delimited_text(text);
    import_from_table(&rows).map(|import| finalize_import(import))
}

fn parse_delimited_text(text: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    field.push('"');
                    chars.next();
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(ch);
            }
        } else {
            match ch {
                '"' => in_quotes = true,
                ',' => row.push(std::mem::take(&mut field)),
                '\r' => {}
                '\n' => {
                    row.push(std::mem::take(&mut field));
                    rows.push(std::mem::take(&mut row));
                }
                _ => field.push(ch),
            }
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}

fn unescape_xml_text(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

fn xlsx_column_index(reference: &str) -> Option<usize> {
    let mut col = 0usize;
    let mut saw = false;
    for ch in reference.chars() {
        if ch.is_ascii_alphabetic() {
            saw = true;
            col = col * 26 + (ch.to_ascii_uppercase() as usize - 'A' as usize + 1);
        } else {
            break;
        }
    }
    saw.then_some(col.saturating_sub(1))
}

fn parse_xlsx_shared_strings(xml: &str) -> Vec<String> {
    let si = regex::Regex::new(r"(?s)<si[^>]*>(.*?)</si>").unwrap();
    let t = regex::Regex::new(r"(?s)<t[^>]*>(.*?)</t>").unwrap();
    si.captures_iter(xml)
        .map(|cap| {
            let mut out = String::new();
            for text in t.captures_iter(&cap[1]) {
                out.push_str(&unescape_xml_text(&text[1]));
            }
            out
        })
        .collect()
}

fn parse_xlsx_sheet(xml: &str, shared: &[String]) -> Vec<Vec<String>> {
    let row_re = regex::Regex::new(r"(?s)<row[^>]*>(.*?)</row>").unwrap();
    let cell_re = regex::Regex::new(r"(?s)<c([^>]*)>(.*?)</c>").unwrap();
    let attr_ref = regex::Regex::new(r#"r="([A-Za-z]+)[0-9]+""#).unwrap();
    let attr_type = regex::Regex::new(r#"t="([^"]+)""#).unwrap();
    let v_re = regex::Regex::new(r"(?s)<v[^>]*>(.*?)</v>").unwrap();
    let t_re = regex::Regex::new(r"(?s)<t[^>]*>(.*?)</t>").unwrap();
    let mut rows = Vec::new();
    for row_cap in row_re.captures_iter(xml) {
        let mut row: Vec<String> = Vec::new();
        for cell_cap in cell_re.captures_iter(&row_cap[1]) {
            let attrs = &cell_cap[1];
            let body = &cell_cap[2];
            let col = attr_ref
                .captures(attrs)
                .and_then(|cap| xlsx_column_index(&cap[1]))
                .unwrap_or(row.len());
            while row.len() <= col {
                row.push(String::new());
            }
            let kind = attr_type
                .captures(attrs)
                .map(|cap| cap[1].to_owned())
                .unwrap_or_default();
            let raw = if kind == "inlineStr" {
                t_re.captures(body)
                    .map(|cap| unescape_xml_text(&cap[1]))
                    .unwrap_or_default()
            } else if kind == "s" {
                v_re.captures(body)
                    .and_then(|cap| cap[1].trim().parse::<usize>().ok())
                    .and_then(|index| shared.get(index).cloned())
                    .unwrap_or_default()
            } else {
                v_re.captures(body)
                    .map(|cap| unescape_xml_text(&cap[1]))
                    .or_else(|| t_re.captures(body).map(|cap| unescape_xml_text(&cap[1])))
                    .unwrap_or_default()
            };
            row[col] = raw.trim().to_owned();
        }
        rows.push(row);
    }
    rows
}

fn zip_read_text(
    archive: &mut zip::ZipArchive<std::io::Cursor<&[u8]>>,
    name: &str,
) -> Option<String> {
    use std::io::Read;
    let mut file = archive.by_name(name).ok()?;
    let mut text = String::new();
    file.read_to_string(&mut text).ok()?;
    Some(text)
}

fn parse_xlsx_import(bytes: &[u8]) -> Result<ConnectionImport, CoreError> {
    use std::io::Cursor;
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes))
        .map_err(|err| CoreError::Validation(format!("无法读取 Excel 文件: {err}")))?;
    let shared = zip_read_text(&mut archive, "xl/sharedStrings.xml")
        .map(|xml| parse_xlsx_shared_strings(&xml))
        .unwrap_or_default();
    let sheet_name = if archive.by_name("xl/worksheets/sheet1.xml").is_ok() {
        "xl/worksheets/sheet1.xml".to_owned()
    } else {
        let mut found = None;
        for index in 0..archive.len() {
            if let Ok(file) = archive.by_index(index) {
                let name = file.name().to_owned();
                if name.starts_with("xl/worksheets/sheet") && name.ends_with(".xml") {
                    found = Some(name);
                    break;
                }
            }
        }
        found.ok_or_else(|| CoreError::Validation("Excel 文件中没有工作表".into()))?
    };
    let sheet_xml = zip_read_text(&mut archive, &sheet_name)
        .ok_or_else(|| CoreError::Validation("读取 Excel 工作表失败".into()))?;
    let rows = parse_xlsx_sheet(&sheet_xml, &shared);
    import_from_table(&rows).map(|import| finalize_import(import))
}

fn import_from_table(rows: &[Vec<String>]) -> Result<ConnectionImport, CoreError> {
    let mut iter = rows
        .iter()
        .filter(|row| row.iter().any(|cell| !cell.trim().is_empty()));
    let header = iter
        .next()
        .ok_or_else(|| CoreError::Validation("表格为空，请先下载导入模板".into()))?;
    let header: Vec<String> = header
        .iter()
        .map(|cell| {
            cell.trim_start_matches('\u{feff}')
                .trim()
                .to_ascii_lowercase()
        })
        .collect();
    let find = |aliases: &[&str]| {
        header
            .iter()
            .position(|cell| aliases.contains(&cell.as_str()))
    };
    let host_i = find(&[
        "host",
        "hostname",
        "address",
        "ip",
        "主机",
        "主机地址",
        "地址",
    ])
    .ok_or_else(|| {
        CoreError::Validation(format!(
            "表头缺少 host 列，请使用导入模板（{}）",
            CSV_TEMPLATE_HEADERS.join(", ")
        ))
    })?;
    let name_i = find(&["name", "label", "alias", "名称", "别名", "连接名称"]);
    let port_i = find(&["port", "端口"]);
    let user_i = find(&["username", "user", "用户名", "用户"]);
    let auth_i = find(&["auth_type", "auth", "认证方式", "认证"]);
    let key_i = find(&[
        "private_key_path",
        "key_path",
        "identity",
        "identityfile",
        "私钥路径",
        "私钥",
    ]);
    let group_i = find(&["group", "分组"]);
    let jump_i = find(&[
        "jump_host",
        "jump",
        "proxy_jump",
        "proxyjump",
        "跳板机",
        "跳板机别名",
    ]);
    let cell = |row: &Vec<String>, index: Option<usize>| -> String {
        index
            .and_then(|index| row.get(index))
            .map(|value| value.trim().to_owned())
            .unwrap_or_default()
    };
    let mut out = ConnectionImport::default();
    let mut seen = BTreeSet::new();
    let mut pending_jumps: Vec<(String, String)> = Vec::new();
    let mut row_no = 1usize;
    for row in iter {
        row_no += 1;
        let host = cell(row, Some(host_i));
        let name = {
            let value = cell(row, name_i);
            if value.is_empty() {
                host.clone()
            } else {
                value
            }
        };
        if host.is_empty() {
            out.skipped += 1;
            out.issues.push(ImportIssue {
                name: if name.is_empty() {
                    format!("第 {row_no} 行")
                } else {
                    name
                },
                reason: "缺少主机地址".into(),
            });
            continue;
        }
        let port = cell(row, port_i)
            .parse::<i32>()
            .ok()
            .filter(|port| (1..=65535).contains(port))
            .unwrap_or(22);
        let username = {
            let value = cell(row, user_i);
            if value.is_empty() {
                crate::ai::local_username()
            } else {
                value
            }
        };
        let key_path = cell(row, key_i);
        let auth_raw = cell(row, auth_i).to_lowercase();
        let is_key = auth_raw.contains("key")
            || auth_raw.contains("私钥")
            || auth_raw.contains("密钥")
            || (auth_raw.is_empty() && !key_path.is_empty());
        let conn_id = format!("csv-{}", out.connections.len());
        let conn = Connection {
            id: conn_id.clone(),
            name,
            host,
            port,
            username,
            auth_type: if is_key {
                "key".into()
            } else {
                "password".into()
            },
            private_key_path: if is_key { key_path } else { String::new() },
            protocol: "ssh".into(),
            group: cell(row, group_i),
            ..Connection::default()
        };
        let jump = cell(row, jump_i);
        if push_unique(&mut out, conn, &mut seen) {
            if !jump.is_empty() {
                pending_jumps.push((conn_id, jump));
            }
        } else {
            out.skipped += 1;
        }
    }
    if out.connections.is_empty() && out.issues.is_empty() {
        return Err(CoreError::Validation("表格中没有可导入的连接".into()));
    }
    let by_name: HashMap<String, String> = out
        .connections
        .iter()
        .map(|conn| (conn.name.trim().to_lowercase(), conn.id.clone()))
        .collect();
    for (id, jump_name) in pending_jumps {
        let Some(jump_id) = by_name.get(&jump_name.trim().to_lowercase()) else {
            continue;
        };
        if let Some(conn) = out.connections.iter_mut().find(|conn| conn.id == id)
            && jump_id != &id
        {
            conn.jump_mode = JumpHostMode::Custom;
            conn.jump_host_id = jump_id.clone();
        }
    }
    out.groups = collect_groups(&out.connections);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_conn(id: &str, name: &str) -> Connection {
        Connection {
            id: id.into(),
            name: name.into(),
            host: format!("{name}.example"),
            port: 22,
            username: "ops".into(),
            password: "p@ssw0rd!zz".into(),
            passphrase: "key-phrase-zz".into(),
            auth_type: "password".into(),
            protocol: "ssh".into(),
            ..Connection::default()
        }
    }

    #[test]
    fn export_redacts_secrets_and_import_remaps_ids_and_jumps() {
        let mut jump = sample_conn("jump-1", "Bastion");
        jump.jump_mode = JumpHostMode::Direct;
        jump.login_command_id = "local-cmd-1".into();
        let mut target = sample_conn("target-1", "App");
        target.jump_mode = JumpHostMode::Custom;
        target.jump_host_id = "jump-1".into();
        let text = export_connections(&[jump.clone(), target.clone()], &["prod".into()]);
        assert!(!text.contains("p@ssw0rd!zz") && !text.contains("key-phrase-zz"));
        assert!(!text.contains("local-cmd-1"));
        assert!(!text.contains("jump-1") || text.contains("\"jump-1\""));

        let imported = parse_import(&text).unwrap();
        assert_eq!(imported.connections.len(), 2);
        assert!(imported.connections.iter().all(|c| c.password.is_empty()));
        assert!(
            imported
                .connections
                .iter()
                .all(|c| c.login_command_id.is_empty())
        );
        let target = imported
            .connections
            .iter()
            .find(|c| c.name == "App")
            .unwrap();
        let jump = imported
            .connections
            .iter()
            .find(|c| c.name == "Bastion")
            .unwrap();
        assert_ne!(target.id, "target-1");
        assert_eq!(target.jump_mode, JumpHostMode::Custom);
        assert_eq!(target.jump_host_id, jump.id);
        assert_eq!(imported.groups, vec!["prod".to_string()]);
    }

    #[test]
    fn openssh_config_parses_hosts_keys_and_proxy_jump() {
        let text = r#"
Host web
    HostName 10.0.0.10
    User deploy
    Port 2222
    IdentityFile ~/.ssh/id_ed25519

Host db
    HostName db.internal
    User ops
    ProxyJump bastion

Host bastion
    HostName 10.0.0.1
    User jump

Host *
    User ignored

Match host nope
    User ignored
"#;
        let import = parse_import(text).unwrap();
        let names: Vec<_> = import.connections.iter().map(|c| c.name.as_str()).collect();
        assert!(names.contains(&"web"));
        assert!(names.contains(&"db"));
        assert!(names.contains(&"bastion"));
        assert!(!names.contains(&"*"));
        assert_eq!(import.skipped, 2);
        let web = import.connections.iter().find(|c| c.name == "web").unwrap();
        assert_eq!(web.host, "10.0.0.10");
        assert_eq!(web.port, 2222);
        assert_eq!(web.username, "deploy");
        assert_eq!(web.auth_type, "key");
        assert!(web.private_key_path.contains(".ssh/id_ed25519"));
        let db = import.connections.iter().find(|c| c.name == "db").unwrap();
        let bastion = import
            .connections
            .iter()
            .find(|c| c.name == "bastion")
            .unwrap();
        assert_eq!(db.jump_mode, JumpHostMode::Custom);
        assert_eq!(db.jump_host_id, bastion.id);
    }

    #[test]
    fn openssh_shared_proxy_jump_host_is_created_once() {
        let text = r#"
Host a
    HostName a.internal
    ProxyJump ops@bastion.example:2222

Host b
    HostName b.internal
    ProxyJump ops@bastion.example:2222
"#;
        let import = parse_import(text).unwrap();
        assert_eq!(import.connections.len(), 3);
        let hops: Vec<_> = import
            .connections
            .iter()
            .filter(|conn| conn.name == "bastion.example")
            .collect();
        assert_eq!(hops.len(), 1);
        assert_eq!(hops[0].host, "bastion.example");
        assert_eq!(hops[0].port, 2222);
        let jumps: Vec<_> = ["a", "b"]
            .iter()
            .map(|name| {
                import
                    .connections
                    .iter()
                    .find(|conn| conn.name == *name)
                    .unwrap()
                    .jump_host_id
                    .clone()
            })
            .collect();
        assert_eq!(jumps[0], hops[0].id);
        assert_eq!(jumps[1], hops[0].id);
    }

    #[test]
    fn xshell_session_imports_basic_fields_and_ignores_passwords() {
        let text = "[CONNECTION]\r\nProtocol=SSH\r\nHost=192.168.1.20\r\nPort=2200\r\n\r\n[CONNECTION:AUTHENTICATION]\r\nUserName=admin\r\nPassword=encrypted\r\nUserKey=C:\\keys\\id_rsa\r\n";
        let import = parse_import(text).unwrap();
        assert_eq!(import.connections.len(), 1);
        let conn = &import.connections[0];
        assert_eq!(conn.name, "192.168.1.20");
        assert_eq!(conn.host, "192.168.1.20");
        assert_eq!(conn.port, 2200);
        assert_eq!(conn.username, "admin");
        assert_eq!(conn.auth_type, "key");
        assert!(conn.private_key_path.contains("id_rsa"));
        assert!(conn.password.is_empty());
    }

    #[test]
    fn termius_json_imports_hosts() {
        let text = r#"{
            "hosts": [
                {"label": "Gateway", "address": "gateway.example", "port": 2222, "username": "root"},
                {"label": "NoUser", "address": "no-user.example"}
            ]
        }"#;
        let import = parse_import(text).unwrap();
        assert_eq!(import.connections.len(), 2);
        let gateway = import
            .connections
            .iter()
            .find(|c| c.name == "Gateway")
            .unwrap();
        assert_eq!(gateway.host, "gateway.example");
        assert_eq!(gateway.port, 2222);
        assert_eq!(gateway.username, "root");
        assert!(!import.connections[1].username.is_empty());
    }

    #[test]
    fn import_path_reads_directory_of_xsh_sessions() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("prod.xsh");
        fs::write(
            &file,
            "[CONNECTION]\nProtocol=SSH\nHost=prod.example\nPort=22\n[CONNECTION:AUTHENTICATION]\nUserName=root\n",
        )
        .unwrap();
        let import = import_connections_from_path(dir.path()).unwrap();
        assert_eq!(import.connections.len(), 1);
        assert_eq!(import.connections[0].name, "prod");
    }

    #[test]
    fn decodes_utf16_xshell_files() {
        let text = "[CONNECTION]\nProtocol=SSH\nHost=win.example\n[CONNECTION:AUTHENTICATION]\nUserName=ops\n";
        let mut bytes = vec![0xFF, 0xFE];
        for unit in text.encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        assert_eq!(decode_text(&bytes), text);
    }

    #[test]
    fn export_refuses_to_overwrite_non_export_file_and_allows_reexport() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.txt");
        fs::write(&path, "important").unwrap();
        let conns = [sample_conn("a", "A")];
        assert!(export_connections_to_path(&path, &conns, &[]).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "important");
        let out = dir.path().join("out.json");
        assert_eq!(export_connections_to_path(&out, &conns, &[]).unwrap(), 1);
        assert_eq!(export_connections_to_path(&out, &conns, &[]).unwrap(), 1);
    }

    #[test]
    fn new_export_formats_round_trip_without_secrets() {
        let mut a = sample_conn("a", "Web One");
        a.group = "prod".into();
        let mut b = sample_conn("b", "DB Two");
        b.group = "test".into();
        b.auth_type = "key".into();
        b.private_key_path = "/keys/id_ed25519".into();
        let conns = [a, b];
        let groups = vec!["prod".to_string(), "test".to_string()];
        let still = |text: &str| {
            assert!(!text.contains("p@ssw0rd!zz"));
            assert!(!text.contains("key-phrase-zz"));
        };
        still(&open_ssh_config_text(&conns));
        still(&termius_json_text(&conns));
        still(&mobaxterm_ini_text(&conns));
        still(&tabby_yaml_text(&conns));
        assert_eq!(
            parse_tabby_yaml(&tabby_yaml_text(&conns)).connections.len(),
            2
        );
        assert_eq!(
            parse_mobaxterm_ini(&mobaxterm_ini_text(&conns))
                .connections
                .len(),
            2
        );
        let ssh = parse_import(&open_ssh_config_text(&conns)).unwrap();
        assert_eq!(ssh.connections.len(), 2);
        assert_eq!(ssh.connections[0].host, "Web One.example");

        let dir = tempfile::tempdir().unwrap();
        for (format, name) in [
            (ExportFormat::Xshell, "xshell"),
            (ExportFormat::FinalShell, "finalshell"),
            (ExportFormat::SecureCrt, "securecrt"),
            (ExportFormat::WindTerm, "windterm"),
            (ExportFormat::Termius, "termius.json"),
            (ExportFormat::MobaXterm, "moba.ini"),
            (ExportFormat::Tabby, "tabby.yaml"),
        ] {
            let path = dir.path().join(name);
            let count = export_connections_as(format, &path, &conns, &groups, None).unwrap();
            assert_eq!(count, 2, "export {name}");
            if !format.is_directory() {
                let text = fs::read_to_string(&path).unwrap();
                still(&text);
            }
            let imported = import_connections_from_path(&path).unwrap();
            assert_eq!(imported.connections.len(), 2, "roundtrip {name}");
            assert!(imported.connections.iter().all(|c| c.password.is_empty()));
        }
        let openssh = dir.path().join("openssh");
        export_connections_as(ExportFormat::OpenSsh, &openssh, &conns, &groups, None).unwrap();
        let imported = import_connections_from_path(&openssh).unwrap();
        assert_eq!(imported.connections.len(), 2);
        assert!(
            fs::read_to_string(&openssh)
                .unwrap()
                .contains("ProxyJump")
                .eq(&false)
        );
    }

    #[test]
    fn export_as_refuses_existing_path_and_filters_group_scope() {
        let dir = tempfile::tempdir().unwrap();
        let a = sample_conn("a", "A");
        let mut b = sample_conn("b", "B");
        b.group = "prod".into();
        let path = dir.path().join("out.ini");
        fs::write(&path, "keep").unwrap();
        assert!(
            export_connections_as(ExportFormat::MobaXterm, &path, &[a, b.clone()], &[], None)
                .is_err()
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), "keep");

        let scoped = dir.path().join("scoped.ini");
        assert_eq!(
            export_connections_as(
                ExportFormat::MobaXterm,
                &scoped,
                &[sample_conn("a", "A"), b],
                &[],
                Some("prod")
            )
            .unwrap(),
            1
        );
        let imported = import_connections_from_path(&scoped).unwrap();
        assert_eq!(imported.connections.len(), 1);
        assert_eq!(imported.connections[0].name, "B");
    }

    #[test]
    fn scoped_export_includes_jump_hosts_and_drops_unused_groups() {
        let mut bastion = sample_conn("bastion", "Bastion");
        bastion.group = "ops".into();
        let mut web = sample_conn("web", "Web");
        web.group = "prod".into();
        web.jump_mode = JumpHostMode::Custom;
        web.jump_host_id = "bastion".into();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("scoped.json");
        let conns = [bastion.clone(), web];
        let groups = vec!["ops".to_string(), "prod".to_string(), "unused".to_string()];
        assert_eq!(
            export_connections_as(ExportFormat::KunTerminal, &path, &conns, &groups, Some("prod"))
                .unwrap(),
            2
        );
        let import = parse_import(&fs::read_to_string(&path).unwrap()).unwrap();
        let names: BTreeSet<_> = import.connections.iter().map(|c| c.name.as_str()).collect();
        assert!(names.contains("Web"));
        assert!(names.contains("Bastion"));
        let imported_web = import.connections.iter().find(|c| c.name == "Web").unwrap();
        assert_eq!(imported_web.jump_mode, JumpHostMode::Custom);
        assert!(import
            .connections
            .iter()
            .any(|c| c.id == imported_web.jump_host_id));
        assert!(!import.groups.iter().any(|group| group == "unused"));
    }

    #[test]
    fn scope_stats_counts_connections_groups_and_jumps() {
        let mut a = sample_conn("a", "A");
        a.group = "prod".into();
        let mut b = sample_conn("b", "B");
        b.group = "prod".into();
        b.jump_mode = JumpHostMode::Custom;
        b.jump_host_id = "a".into();
        let all = export_scope_stats(&[a.clone(), b.clone()], None);
        assert_eq!((all.connections, all.groups, all.jumps), (2, 1, 1));
        let prod = export_scope_stats(&[a, b], Some("prod"));
        assert_eq!(prod.connections, 2);
    }

    #[test]
    fn template_download_does_not_overwrite_an_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join(CSV_TEMPLATE_FILENAME);
        fs::write(&first, "edited by user").unwrap();
        let second = next_template_path(dir.path());
        assert_eq!(second.file_name().unwrap(), "KunTerminal-connections-template-2.csv");
        fs::write(&second, "edited again").unwrap();
        let third = next_template_path(dir.path());
        assert_eq!(third.file_name().unwrap(), "KunTerminal-connections-template-3.csv");
        assert_eq!(fs::read_to_string(first).unwrap(), "edited by user");
    }

    #[test]
    fn import_sources_exclude_termius_and_include_csv() {
        let kinds = ImportSourceKind::ALL;
        assert_eq!(kinds.len(), 8);
        assert!(kinds.contains(&ImportSourceKind::Csv));
        assert!(!kinds.iter().any(|kind| kind.label() == "Termius"));
    }

    #[test]
    fn csv_template_imports_and_resolves_jump_host() {
        let import = parse_csv_import(&connections_csv_template()).unwrap();
        assert_eq!(import.connections.len(), 5);
        let cache = import
            .connections
            .iter()
            .find(|conn| conn.name == "生产环境-缓存")
            .unwrap();
        let jump = import
            .connections
            .iter()
            .find(|conn| conn.name == "旧跳板机")
            .unwrap();
        assert_eq!(cache.jump_mode, JumpHostMode::Custom);
        assert_eq!(cache.jump_host_id, jump.id);
        assert_eq!(import.groups.len(), 3);
        for group in ["生产", "测试", "默认"] {
            assert!(import.groups.iter().any(|item| item == group));
        }

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("connections.csv");
        fs::write(&path, connections_csv_template()).unwrap();
        let imported = import_connections_from_path(&path).unwrap();
        assert_eq!(imported.connections.len(), 5);
        assert!(
            imported
                .connections
                .iter()
                .all(|conn| conn.password.is_empty())
        );
    }

    #[test]
    fn xlsx_shared_strings_import_round_trip() {
        use std::io::{Cursor, Write};
        let rows = parse_delimited_text(&connections_csv_template());
        let mut shared = Vec::new();
        let mut shared_xml = String::from("<sst>");
        let mut sheet_xml = String::from("<worksheet><sheetData>");
        for (row_index, row) in rows.iter().enumerate() {
            sheet_xml.push_str(&format!("<row r=\"{}\">", row_index + 1));
            for (col_index, cell) in row.iter().enumerate() {
                let index = shared.len();
                shared.push(cell.clone());
                shared_xml.push_str(&format!(
                    "<si><t>{}</t></si>",
                    cell.replace('&', "&amp;").replace('<', "&lt;")
                ));
                let col = (b'A' + col_index as u8) as char;
                sheet_xml.push_str(&format!(
                    "<c r=\"{col}{}\" t=\"s\"><v>{index}</v></c>",
                    row_index + 1
                ));
            }
            sheet_xml.push_str("</row>");
        }
        shared_xml.push_str("</sst>");
        sheet_xml.push_str("</sheetData></worksheet>");

        let mut buf = Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut buf);
            let options = zip::write::SimpleFileOptions::default();
            zip.start_file("xl/sharedStrings.xml", options).unwrap();
            zip.write_all(shared_xml.as_bytes()).unwrap();
            zip.start_file("xl/worksheets/sheet1.xml", options).unwrap();
            zip.write_all(sheet_xml.as_bytes()).unwrap();
            zip.finish().unwrap();
        }
        let import = parse_xlsx_import(buf.get_ref()).unwrap();
        assert_eq!(import.connections.len(), 5);
        assert_eq!(import.groups.len(), 3);
        assert!(
            import
                .connections
                .iter()
                .any(|conn| conn.name == "生产环境-缓存" && conn.jump_mode == JumpHostMode::Custom)
        );
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("connections.xlsx");
        fs::write(&path, buf.get_ref()).unwrap();
        assert_eq!(
            import_connections_from_path(&path)
                .unwrap()
                .connections
                .len(),
            5
        );
    }

    #[cfg(unix)]
    #[test]
    fn import_directory_skips_symlinked_directories() {
        let dir = tempfile::tempdir().unwrap();
        let sessions = dir.path().join("sessions");
        fs::create_dir(&sessions).unwrap();
        fs::write(
            sessions.join("prod.xsh"),
            "[CONNECTION]\nProtocol=SSH\nHost=prod.example\nPort=22\n[CONNECTION:AUTHENTICATION]\nUserName=root\n",
        )
        .unwrap();
        std::os::unix::fs::symlink(dir.path(), sessions.join("loop")).unwrap();
        let import = import_connections_from_path(dir.path()).unwrap();
        assert_eq!(import.connections.len(), 1);
        assert_eq!(import.connections[0].name, "prod");
    }
}
