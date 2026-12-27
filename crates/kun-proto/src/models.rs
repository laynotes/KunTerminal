use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::AiContextSettings;
use crate::aliases::CommandAlias;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IpcError {
    pub code: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IpcRequest {
    pub id: String,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IpcResponse {
    pub id: String,
    #[serde(default)]
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<IpcError>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IpcEvent {
    pub event: String,
    #[serde(default)]
    pub payload: Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    pub name: String,
    pub version: String,
    pub runtime: String,
    pub description: String,
}

impl Default for AppInfo {
    fn default() -> Self {
        Self {
            name: "KunTerminal".to_string(),
            version: "2.0.0-m1".to_string(),
            runtime: "Rust + GPUI".to_string(),
            description: "Cross-platform SSH, SFTP and local terminal client.".to_string(),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum JumpHostMode {
    #[default]
    Inherit,
    Direct,
    Custom,
}

impl JumpHostMode {
    pub fn is_inherit(&self) -> bool {
        *self == Self::Inherit
    }
}

/// Display preferences belong to the saved profile, independent of its group.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ConnectionMarks {
    pub favorite: bool,
    pub pinned: bool,
    pub production: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Connection {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub host: String,
    #[serde(default = "default_ssh_port")]
    pub port: i32,
    #[serde(default)]
    pub username: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub password: String,
    #[serde(default)]
    pub auth_type: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub private_key_path: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub private_key_name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub passphrase: String,
    #[serde(default)]
    pub protocol: String,
    #[serde(default)]
    pub os_type: String,
    #[serde(default)]
    pub group: String,
    #[serde(flatten)]
    pub marks: ConnectionMarks,
    #[serde(default)]
    pub last_connected: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub demo: bool,
    #[serde(default, skip_serializing_if = "JumpHostMode::is_inherit")]
    pub jump_mode: JumpHostMode,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub jump_host_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub login_command_id: String,
    /// None follows the global SSH preference.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_reconnect: Option<bool>,
    #[serde(default)]
    pub mcp_allowed: bool,
    /// An explicit policy belongs to a manual grant. Legacy grants follow Settings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_policy: Option<McpPolicy>,
    /// Source application for imported connections (empty for manual ones).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub imported_from: String,
    /// Imported connection whose password/key still needs to be supplied.
    #[serde(default, skip_serializing_if = "is_false")]
    pub needs_credentials: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

fn default_ssh_port() -> i32 {
    22
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionTestResult {
    pub ok: bool,
    pub message: String,
    #[serde(default)]
    pub latency: String,
    #[serde(default)]
    pub protocol: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandGroup {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResourceScope {
    #[default]
    Global,
    Group,
    Private,
}

impl ResourceScope {
    /// Lower number has higher precedence when resolving/sorting: Private > Group > Global.
    pub fn priority(self) -> u8 {
        match self {
            Self::Private => 0,
            Self::Group => 1,
            Self::Global => 2,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SwitchStrategy {
    /// Directly run `su - <target>` (including `su - root`).
    #[default]
    DirectSu,
    /// Two-hop `su - root` followed by `su - <target>` (`target != "root"`).
    ViaRootSu,
    /// Run `sudo -i` / `sudo -iu <target>` (password optional for `NOPASSWD`).
    Sudo,
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SwitchUserSpec {
    pub strategy: SwitchStrategy,
    pub target_user: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub password: String,
    #[serde(default)]
    pub has_password: bool,
}

impl std::fmt::Debug for SwitchUserSpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SwitchUserSpec")
            .field("strategy", &self.strategy)
            .field("target_user", &self.target_user)
            .field(
                "password",
                &if self.password.is_empty() {
                    ""
                } else {
                    "[redacted]"
                },
            )
            .field("has_password", &self.has_password)
            .finish()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomCommand {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub command: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub group_id: String,
    #[serde(default)]
    pub scope: ResourceScope,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub connection_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub server_group: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shells: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<CommandStep>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub switch_user: Option<SwitchUserSpec>,
    #[serde(default)]
    pub mcp_allowed: bool,
}

impl CustomCommand {
    pub fn matches_context(&self, connection_id: Option<&str>, server_group: Option<&str>) -> bool {
        match self.scope {
            ResourceScope::Global => true,
            ResourceScope::Group => server_group
                .map(str::trim)
                .filter(|g| !g.is_empty())
                .is_some_and(|g| g.eq_ignore_ascii_case(self.server_group.trim())),
            ResourceScope::Private => connection_id
                .filter(|id| !id.is_empty())
                .is_some_and(|id| id == self.connection_id),
        }
    }

    pub fn applies_to_shell(&self, shell_family: &str) -> bool {
        if shell_family.is_empty() {
            return true;
        }
        if self.switch_user.is_some() {
            return shell_family == "posix";
        }
        if self.shells.is_empty() {
            return true;
        }
        self.shells.iter().any(|s| s == shell_family)
    }
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CommandStep {
    pub id: String,
    pub wait_for: String,
    pub send: String,
    pub secret: bool,
}

impl std::fmt::Debug for CommandStep {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CommandStep")
            .field("id", &self.id)
            .field("wait_for", &self.wait_for)
            .field(
                "send",
                &if self.secret {
                    "[redacted]"
                } else {
                    &self.send
                },
            )
            .field("secret", &self.secret)
            .finish()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandCollapseState {
    #[serde(default)]
    pub open_key: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandState {
    #[serde(default)]
    pub groups: Vec<CommandGroup>,
    #[serde(default)]
    pub commands: Vec<CustomCommand>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<CommandAlias>,
    #[serde(default)]
    pub hidden_builtin_commands: Vec<String>,
    #[serde(default)]
    pub collapsed_groups: CommandCollapseState,
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiApiProvider {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub base_url: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub api_key: String,
    /// UI metadata, never persisted in place of the credential.
    #[serde(skip)]
    pub has_api_key: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<String>,
    #[serde(default)]
    pub multi_modal: bool,
    /// Zero uses the default timeout for each operation.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub timeout_seconds: u64,
    /// Values are encrypted at rest and blank in the settings UI.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub custom_headers: BTreeMap<String, String>,
}

fn is_zero(value: &u64) -> bool {
    *value == 0
}

impl std::fmt::Debug for AiApiProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AiApiProvider")
            .field("id", &self.id)
            .field("kind", &self.kind)
            .field("models", &self.models)
            .field("timeout_seconds", &self.timeout_seconds)
            .field("custom_header_count", &self.custom_headers.len())
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AIProviderSettings {
    #[serde(default)]
    pub mode: String,
    #[serde(default)]
    pub local_command: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub local_model: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reasoning_effort: String,
    #[serde(default, rename = "openAIBaseURL", alias = "openaiBaseUrl")]
    pub openai_base_url: String,
    #[serde(
        default,
        rename = "openAIAPIKey",
        alias = "openaiApiKey",
        skip_serializing_if = "String::is_empty"
    )]
    pub openai_api_key: String,
    #[serde(skip)]
    pub has_openai_api_key: bool,
    #[serde(default, rename = "openAIModel", alias = "openaiModel")]
    pub openai_model: String,
    #[serde(
        default,
        rename = "openAIModels",
        alias = "openaiModels",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub openai_models: Vec<String>,
    #[serde(default, rename = "openAIMultiModal", alias = "openaiMultiModal")]
    pub openai_multi_modal: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub providers: Vec<AiApiProvider>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub active_provider_id: String,
    #[serde(default)]
    pub local_cli_mcp: bool,
}

impl std::fmt::Debug for AIProviderSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AIProviderSettings")
            .field("mode", &self.mode)
            .field("active_provider_id", &self.active_provider_id)
            .field("providers", &self.providers)
            .finish_non_exhaustive()
    }
}

/// Desktop-owned approval policy. Older configurations use Standard.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum McpPolicy {
    #[default]
    Standard,
    Open,
    #[serde(other)]
    Strict,
}

/// The desktop snapshots these limits when a new investigation starts.
/// Only an explicit "unlimited" value removes the cap. Missing and malformed
/// settings must keep the default bound without invalidating the rest of the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "Value", rename_all = "camelCase")]
pub struct AiInvestigationSettings {
    #[serde(serialize_with = "serialize_step_limit")]
    pub max_steps: Option<usize>,
    pub continuation_steps: usize,
    pub detect_repeats: bool,
    pub failure_limit: usize,
}

impl Default for AiInvestigationSettings {
    fn default() -> Self {
        Self {
            max_steps: Some(20),
            continuation_steps: 10,
            detect_repeats: true,
            failure_limit: 3,
        }
    }
}

impl AiInvestigationSettings {
    pub fn normalized(mut self) -> Self {
        let defaults = Self::default();
        if self.max_steps == Some(0) {
            self.max_steps = defaults.max_steps;
        }
        if !matches!(self.continuation_steps, 5 | 10 | 20) {
            self.continuation_steps = defaults.continuation_steps;
        }
        if !matches!(self.failure_limit, 2 | 3 | 5) {
            self.failure_limit = defaults.failure_limit;
        }
        self
    }
}

impl From<Value> for AiInvestigationSettings {
    fn from(value: Value) -> Self {
        let defaults = Self::default();
        let number = |key: &str| value[key].as_u64().and_then(|n| usize::try_from(n).ok());
        Self {
            max_steps: if value["maxSteps"] == "unlimited" {
                None
            } else {
                number("maxSteps").or(defaults.max_steps)
            },
            continuation_steps: number("continuationSteps").unwrap_or(defaults.continuation_steps),
            detect_repeats: value["detectRepeats"]
                .as_bool()
                .unwrap_or(defaults.detect_repeats),
            failure_limit: number("failureLimit").unwrap_or(defaults.failure_limit),
        }
        .normalized()
    }
}

fn serialize_step_limit<S: serde::Serializer>(
    limit: &Option<usize>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    match limit {
        None => serializer.serialize_str("unlimited"),
        Some(n) => n.serialize(serializer),
    }
}

/// Shared retention policy applied separately to `logs/ai/` and `logs/mcp/`.
/// Missing and malformed fields fall back to defaults without breaking config loading.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CallLogRetentionSettings {
    pub retention_days: u32,
    pub max_file_mb: u32,
}

impl Default for CallLogRetentionSettings {
    fn default() -> Self {
        Self {
            retention_days: 7,
            max_file_mb: 20,
        }
    }
}

impl CallLogRetentionSettings {
    pub const MIN_DAYS: u32 = 1;
    pub const MAX_DAYS: u32 = 3650;
    pub const MIN_FILE_MB: u32 = 1;
    pub const MAX_FILE_MB: u32 = 1024;

    pub fn normalized(mut self) -> Self {
        self.retention_days = self.retention_days.clamp(Self::MIN_DAYS, Self::MAX_DAYS);
        self.max_file_mb = self.max_file_mb.clamp(Self::MIN_FILE_MB, Self::MAX_FILE_MB);
        self
    }
}

impl From<Value> for CallLogRetentionSettings {
    fn from(value: Value) -> Self {
        let defaults = Self::default();
        let positive_u32 = |key: &str| {
            value
                .get(key)
                .and_then(Value::as_u64)
                .filter(|&v| v >= 1 && v <= u32::MAX as u64)
                .map(|v| v as u32)
        };
        Self {
            retention_days: positive_u32("retentionDays").unwrap_or(defaults.retention_days),
            max_file_mb: positive_u32("maxFileMb").unwrap_or(defaults.max_file_mb),
        }
        .normalized()
    }
}

impl<'de> Deserialize<'de> for CallLogRetentionSettings {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Value::deserialize(deserializer).map(Self::from)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TerminalCursorStyle {
    #[default]
    Block,
    Underline,
    Beam,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TerminalRightClickAction {
    #[default]
    Paste,
    Menu,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TerminalBellMode {
    #[default]
    None,
    Visual,
    Sound,
}

pub const DEFAULT_TERMINAL_LINE_HEIGHT_PERCENT: u16 = 125;
pub const DEFAULT_TERMINAL_SCROLLBACK_LINES: u32 = 10_000;

fn default_terminal_line_height_percent() -> u16 {
    DEFAULT_TERMINAL_LINE_HEIGHT_PERCENT
}

fn default_terminal_scrollback_lines() -> u32 {
    DEFAULT_TERMINAL_SCROLLBACK_LINES
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    #[serde(default)]
    pub ssh_reconnect: ReconnectSettings,
    #[serde(default = "default_keepalive")]
    pub keepalive: i32,
    #[serde(default = "default_max_transfers")]
    pub max_transfers: i32,
    #[serde(default = "default_font_size")]
    pub terminal_font_size: i32,
    #[serde(default = "default_font_family")]
    pub terminal_font_family: String,
    #[serde(default = "default_terminal_line_height_percent")]
    pub terminal_line_height_percent: u16,
    #[serde(default)]
    pub terminal_cursor_style: TerminalCursorStyle,
    #[serde(default)]
    pub terminal_cursor_blink: bool,
    #[serde(default = "default_true")]
    pub terminal_copy_on_select: bool,
    #[serde(default)]
    pub terminal_right_click_action: TerminalRightClickAction,
    #[serde(default = "default_terminal_scrollback_lines")]
    pub terminal_scrollback_lines: u32,
    #[serde(default)]
    pub terminal_confirm_multiline_paste: bool,
    #[serde(default = "default_true")]
    pub terminal_selection_ask_ai: bool,
    #[serde(default = "default_true")]
    pub terminal_option_as_meta: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub terminal_shell: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub terminal_theme: String,
    #[serde(default)]
    pub terminal_bell: TerminalBellMode,
    #[serde(default = "default_true")]
    pub enable_animate: bool,
    #[serde(default = "default_true")]
    pub auto_apply_aliases: bool,
    #[serde(default)]
    pub local_home: String,
    #[serde(default = "default_theme")]
    pub theme: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub light_skin: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub dark_skin: String,
    #[serde(default = "default_language")]
    pub language: String,
    #[serde(default)]
    pub background_session_service: bool,
    #[serde(default)]
    pub mcp_enabled: bool,
    /// Enable the local stdio bridge transport (`--mcp-stdio`).
    #[serde(default = "default_true")]
    pub mcp_stdio_enabled: bool,
    /// Enable the Streamable HTTP transport (`/mcp`) hosted by the desktop app.
    #[serde(default)]
    pub mcp_http_enabled: bool,
    /// Bind address for Streamable HTTP (`127.0.0.1` or `0.0.0.0`).
    #[serde(default = "default_mcp_http_bind")]
    pub mcp_http_bind: String,
    /// TCP port for Streamable HTTP (`1024..=65535`).
    #[serde(default = "default_mcp_http_port")]
    pub mcp_http_port: u16,
    /// Strictly enforce `Origin` and `Host` checks against DNS rebinding / CSRF.
    #[serde(default = "default_true")]
    pub mcp_http_origin_strict: bool,
    /// Optional explicit allowlist of browser origins when strict origin checking is enabled.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mcp_http_allowed_origins: Vec<String>,
    /// Emit `notifications/progress` events for transfers and queued approvals.
    #[serde(default = "default_true")]
    pub mcp_progress_enabled: bool,
    /// A live overlay, independent of saved per-connection grants.
    #[serde(default)]
    pub mcp_allow_all_ssh: bool,
    /// A live overlay allowing all eligible quick commands (including standard switch-user).
    #[serde(default)]
    pub mcp_allow_all_commands: bool,
    #[serde(default)]
    pub mcp_policy: McpPolicy,
    /// Shortcut overrides keyed by shortcut id, e.g. `{"findInTerminal": "ctrl-alt-f"}`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub keybindings: BTreeMap<String, String>,
    #[serde(default)]
    pub ai: AIProviderSettings,
    #[serde(default)]
    pub ai_investigation: AiInvestigationSettings,
    #[serde(default)]
    pub ai_context: AiContextSettings,
    #[serde(default)]
    pub call_log_retention: CallLogRetentionSettings,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            ssh_reconnect: ReconnectSettings::default(),
            keepalive: default_keepalive(),
            max_transfers: default_max_transfers(),
            terminal_font_size: default_font_size(),
            terminal_font_family: default_font_family(),
            terminal_line_height_percent: default_terminal_line_height_percent(),
            terminal_cursor_style: TerminalCursorStyle::default(),
            terminal_cursor_blink: false,
            terminal_copy_on_select: true,
            terminal_right_click_action: TerminalRightClickAction::default(),
            terminal_scrollback_lines: default_terminal_scrollback_lines(),
            terminal_confirm_multiline_paste: false,
            terminal_selection_ask_ai: true,
            terminal_option_as_meta: true,
            terminal_shell: String::new(),
            terminal_theme: String::new(),
            terminal_bell: TerminalBellMode::default(),
            enable_animate: true,
            auto_apply_aliases: true,
            local_home: String::new(),
            theme: default_theme(),
            light_skin: String::new(),
            dark_skin: String::new(),
            language: default_language(),
            background_session_service: false,
            mcp_enabled: false,
            mcp_stdio_enabled: true,
            mcp_http_enabled: false,
            mcp_http_bind: default_mcp_http_bind(),
            mcp_http_port: default_mcp_http_port(),
            mcp_http_origin_strict: true,
            mcp_http_allowed_origins: Vec::new(),
            mcp_progress_enabled: true,
            mcp_allow_all_ssh: false,
            mcp_allow_all_commands: false,
            mcp_policy: McpPolicy::default(),
            keybindings: BTreeMap::new(),
            ai: AIProviderSettings::default(),
            ai_investigation: AiInvestigationSettings::default(),
            ai_context: AiContextSettings::default(),
            call_log_retention: CallLogRetentionSettings::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ReconnectSettings {
    pub enabled: bool,
    pub attempts: u32,
    pub initial_seconds: u32,
    pub max_seconds: u32,
}

impl Default for ReconnectSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            attempts: 5,
            initial_seconds: 2,
            max_seconds: 30,
        }
    }
}

impl ReconnectSettings {
    pub fn normalized(mut self) -> Self {
        self.attempts = self.attempts.clamp(1, 20);
        self.initial_seconds = self.initial_seconds.clamp(1, 300);
        self.max_seconds = self.max_seconds.clamp(self.initial_seconds, 300);
        self
    }

    pub fn delay(self, attempt: u32) -> Option<u32> {
        let policy = self.normalized();
        if !(1..=policy.attempts).contains(&attempt) {
            return None;
        }
        Some((policy.initial_seconds << (attempt - 1)).min(policy.max_seconds))
    }
}

fn default_keepalive() -> i32 {
    45
}

fn default_max_transfers() -> i32 {
    5
}

fn default_font_size() -> i32 {
    14
}

pub const DEFAULT_TERMINAL_FONT_FAMILY: &str =
    "JetBrains Mono, SFMono-Regular, Consolas, monospace";

fn default_font_family() -> String {
    DEFAULT_TERMINAL_FONT_FAMILY.to_owned()
}

fn default_true() -> bool {
    true
}

fn default_theme() -> String {
    "dark".to_string()
}

pub const DEFAULT_MCP_HTTP_BIND: &str = "127.0.0.1";
pub const DEFAULT_MCP_HTTP_PORT: u16 = 39178;

fn default_mcp_http_bind() -> String {
    DEFAULT_MCP_HTTP_BIND.to_owned()
}

fn default_mcp_http_port() -> u16 {
    DEFAULT_MCP_HTTP_PORT
}

fn default_language() -> String {
    "zh".to_string()
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionInfo {
    pub id: String,
    #[serde(default)]
    pub ssh_port: u16,
    #[serde(default)]
    pub connection_id: String,
    pub name: String,
    #[serde(default)]
    pub host: String,
    #[serde(default)]
    pub username: String,
    pub protocol: String,
    pub os_type: String,
    pub mode: String,
    pub started_at: String,
    #[serde(default)]
    pub remote_home: String,
    /// Shell family for alias injection: posix | powershell | cmd | empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub shell: String,
}

/// One-shot command output (mapped from Go `models.TerminalOutput`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandExecutionOutput {
    pub input: String,
    #[serde(default)]
    pub output: Vec<String>,
    pub exit_code: i32,
    #[serde(default)]
    pub cwd: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileEntry {
    pub name: String,
    pub path: String,
    #[serde(rename = "type")]
    pub entry_type: String,
    pub size: String,
    pub bytes: i64,
    #[serde(default, rename = "mtime", alias = "modifiedAt")]
    pub modified_at: String,
    #[serde(default)]
    pub permission: String,
    #[serde(default)]
    pub symlink: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub owner: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub group: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub links: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PortForwardScope {
    #[default]
    Private,
    Shared,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PortForwardDirection {
    #[default]
    Local,
    Remote,
}

/// How a remote forward handles incoming server-side connections.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PortForwardKind {
    /// Forward every server-side connection to a fixed local target.
    #[default]
    Fixed,
    /// Expose a loopback SOCKS5 proxy on the server via the SSH tunnel.
    Socks5,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PortForwardRule {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub scope: PortForwardScope,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub connection_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub group: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub direction: PortForwardDirection,
    #[serde(default)]
    pub kind: PortForwardKind,
    #[serde(default = "default_loopback_host")]
    pub local_host: String,
    #[serde(default)]
    pub local_port: u16,
    #[serde(default = "default_loopback_host")]
    pub remote_host: String,
    #[serde(default)]
    pub remote_port: u16,
    #[serde(default)]
    pub auto_start: bool,
    #[serde(default)]
    pub open_browser: bool,
}

impl PortForwardRule {
    pub fn is_shared(&self) -> bool {
        self.scope == PortForwardScope::Shared
    }

    pub fn applies_to(&self, conn: &Connection) -> bool {
        match self.scope {
            PortForwardScope::Private => self.connection_id == conn.id,
            PortForwardScope::Shared => self.group.trim() == conn.group.trim(),
        }
    }
}

fn default_loopback_host() -> String {
    "127.0.0.1".to_string()
}

/// Top-level JSON persisted in legacy `KunTerminal/config.json`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacyConfigState {
    #[serde(default)]
    pub connections: Vec<Connection>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub connection_groups: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub group_jump_hosts: BTreeMap<String, String>,
    #[serde(default)]
    pub settings: Settings,
    #[serde(default)]
    pub commands: CommandState,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub port_forwards: Vec<PortForwardRule>,
    #[serde(default)]
    pub ai_tasks: Vec<Value>,
    #[serde(default)]
    pub ai_audit_records: Vec<Value>,
    #[serde(default)]
    pub ai_knowledge_documents: Vec<Value>,
    #[serde(default)]
    pub ai_server_memories: Vec<Value>,
    #[serde(default, rename = "customAISkills", alias = "customAiSkills")]
    pub custom_ai_skills: Vec<Value>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn investigation_limits_migrate_each_field_and_require_explicit_unlimited() {
        let legacy: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(legacy.ai_investigation, AiInvestigationSettings::default());
        let mut limits: AiInvestigationSettings = serde_json::from_value(serde_json::json!({
            "maxSteps": null, "continuationSteps": 20, "detectRepeats": false, "failureLimit": 2,
        }))
        .unwrap();
        assert_eq!(limits.max_steps, Some(20));
        assert_eq!(limits.continuation_steps, 20);
        assert!(!limits.detect_repeats);
        assert_eq!(limits.failure_limit, 2);
        for limit in [None, Some(1), Some(73), Some(usize::MAX)] {
            limits.max_steps = limit;
            let encoded = serde_json::to_value(limits).unwrap();
            if limit.is_none() {
                assert_eq!(encoded["maxSteps"], "unlimited");
            }
            assert_eq!(
                serde_json::from_value::<AiInvestigationSettings>(encoded).unwrap(),
                limits
            );
        }
    }

    #[test]
    fn call_log_retention_defaults_fallbacks_clamping_and_round_trip() {
        let legacy: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(
            legacy.call_log_retention,
            CallLogRetentionSettings::default()
        );
        assert_eq!(legacy.call_log_retention.retention_days, 7);
        assert_eq!(legacy.call_log_retention.max_file_mb, 20);

        let partial: CallLogRetentionSettings =
            serde_json::from_value(serde_json::json!({"retentionDays": 30, "maxFileMb": 0}))
                .unwrap();
        assert_eq!(partial.retention_days, 30);
        assert_eq!(partial.max_file_mb, 20);

        for bad in [
            serde_json::json!(null),
            serde_json::json!(false),
            serde_json::json!({"retentionDays": -5, "maxFileMb": "50"}),
            serde_json::json!({"retentionDays": 0, "maxFileMb": null}),
        ] {
            assert_eq!(
                serde_json::from_value::<CallLogRetentionSettings>(bad).unwrap(),
                CallLogRetentionSettings::default()
            );
        }

        let clamped: CallLogRetentionSettings =
            serde_json::from_value(serde_json::json!({"retentionDays": 99999, "maxFileMb": 99999}))
                .unwrap();
        assert_eq!(clamped.retention_days, CallLogRetentionSettings::MAX_DAYS);
        assert_eq!(clamped.max_file_mb, CallLogRetentionSettings::MAX_FILE_MB);

        let custom = CallLogRetentionSettings {
            retention_days: 14,
            max_file_mb: 50,
        };
        let encoded = serde_json::to_value(custom).unwrap();
        assert_eq!(
            encoded,
            serde_json::json!({"retentionDays": 14, "maxFileMb": 50})
        );
        assert_eq!(
            serde_json::from_value::<CallLogRetentionSettings>(encoded).unwrap(),
            custom
        );
    }

    #[test]
    fn deserializes_legacy_go_config_fields() {
        let json = r#"{
            "connections": [{
                "id": "conn-1",
                "name": "Prod Web",
                "host": "10.0.0.10",
                "port": 22,
                "username": "root",
                "password": "enc:v1:abc",
                "authType": "password",
                "protocol": "ssh",
                "osType": "linux",
                "group": "生产环境",
                "lastConnected": "2026-08-10",
                "status": "disconnected",
                "demo": false
            }],
            "settings": {
                "keepalive": 45,
                "maxTransfers": 5,
                "terminalFontSize": 15,
                "terminalFontFamily": "JetBrains Mono",
                "enableAnimate": true,
                "localHome": "/Users/test",
                "theme": "dark",
                "language": "zh",
                "ai": {
                    "mode": "openai",
                    "localCommand": "codex",
                    "openAIBaseURL": "https://api.openai.com",
                    "openAIAPIKey": "enc:v1:secret",
                    "openAIModel": "gpt-4o",
                    "openAIModels": ["gpt-4o", "gpt-4.1"],
                    "openAIMultiModal": true
                }
            },
            "commands": {
                "groups": [{"id": "g1", "name": "My commands"}],
                "commands": [],
                "hiddenBuiltinCommands": [],
                "collapsedGroups": {"openKey": "system"}
            }
        }"#;

        let parsed: LegacyConfigState = serde_json::from_str(json).unwrap();
        assert_eq!(parsed.connections.len(), 1);
        assert_eq!(parsed.connections[0].name, "Prod Web");
        assert_eq!(parsed.settings.terminal_font_size, 15);
        assert!(parsed.settings.auto_apply_aliases);
        assert_eq!(parsed.settings.ai.openai_base_url, "https://api.openai.com");
        assert_eq!(parsed.settings.ai.openai_api_key, "enc:v1:secret");
        assert_eq!(parsed.settings.ai.openai_model, "gpt-4o");
        assert_eq!(parsed.settings.ai.openai_models, vec!["gpt-4o", "gpt-4.1"]);
        assert!(parsed.settings.ai.openai_multi_modal);

        // Ensure re-serialization keeps legacy keys exact.
        let roundtrip = serde_json::to_value(&parsed.settings.ai).unwrap();
        assert!(roundtrip.get("openAIBaseURL").is_some());
        assert!(roundtrip.get("openAIAPIKey").is_some());
        assert!(roundtrip.get("openAIModel").is_some());
        assert!(roundtrip.get("openAIModels").is_some());
        assert!(roundtrip.get("openAIMultiModal").is_some());
    }

    #[test]
    fn quick_command_steps_and_login_binding_are_optional_in_legacy_configs() {
        let legacy: LegacyConfigState = serde_json::from_str(
            r#"{"connections":[{"id":"c1"}],"commands":{"commands":[{"id":"run","command":"pwd"}]}}"#,
        )
        .unwrap();
        assert!(legacy.connections[0].login_command_id.is_empty());
        assert!(legacy.commands.commands[0].steps.is_empty());
        let mut json = serde_json::to_value(legacy).unwrap();
        assert!(json["connections"][0].get("loginCommandId").is_none());
        assert!(json["commands"]["commands"][0].get("steps").is_none());

        json["connections"][0]["loginCommandId"] = "switch".into();
        json["commands"]["commands"][0] = serde_json::json!({
            "id": "switch",
            "steps": [
                {"id": "a", "send": "su - root"},
                {"id": "b", "waitFor": "Password:", "send": "private-input", "secret": true}
            ]
        });
        let parsed: LegacyConfigState = serde_json::from_value(json).unwrap();
        assert_eq!(parsed.connections[0].login_command_id, "switch");
        let command = &parsed.commands.commands[0];
        assert!(command.command.is_empty());
        assert!(!command.steps[0].secret);
        assert_eq!(command.steps[1].wait_for, "Password:");
        assert!(!format!("{command:?}").contains("private-input"));
    }

    #[test]
    fn roundtrips_multi_provider_and_reasoning_effort_fields() {
        let ai = AIProviderSettings {
            mode: "openai".into(),
            local_command: "codex".into(),
            local_model: "gpt-5.4".into(),
            reasoning_effort: "medium".into(),
            openai_base_url: "https://api.deepseek.com".into(),
            openai_api_key: "secret".into(),
            openai_model: "deepseek-chat".into(),
            openai_models: vec!["deepseek-chat".into()],
            openai_multi_modal: false,
            providers: vec![AiApiProvider {
                id: "p-deepseek".into(),
                name: "DeepSeek".into(),
                kind: "deepseek".into(),
                base_url: "https://api.deepseek.com".into(),
                api_key: "secret".into(),
                models: vec!["deepseek-chat".into(), "deepseek-reasoner".into()],
                multi_modal: false,
                timeout_seconds: 45,
                custom_headers: BTreeMap::from([("X-Client".into(), "private-value".into())]),
                ..Default::default()
            }],
            active_provider_id: "p-deepseek".into(),
            ..Default::default()
        };
        let encoded = serde_json::to_string(&ai).unwrap();
        let decoded: AIProviderSettings = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, ai);
        assert!(encoded.contains("timeoutSeconds"));
        assert!(encoded.contains("customHeaders"));
        assert!(!format!("{ai:?}").contains("private-value"));
        assert!(!format!("{ai:?}").contains("secret"));
        let legacy: AiApiProvider = serde_json::from_str(r#"{"id":"old"}"#).unwrap();
        assert_eq!(legacy.timeout_seconds, 0);
        assert!(legacy.custom_headers.is_empty());
    }

    #[test]
    fn file_entry_uses_mtime_key() {
        let json = r#"{
            "name": "app.log",
            "path": "/var/log/app.log",
            "type": "file",
            "size": "1.2 KB",
            "bytes": 1200,
            "mtime": "2026-08-10 10:00"
        }"#;
        let entry: FileEntry = serde_json::from_str(json).unwrap();
        assert_eq!(entry.modified_at, "2026-08-10 10:00");
        let val = serde_json::to_value(&entry).unwrap();
        assert!(val.get("mtime").is_some());
        assert!(val.get("modifiedAt").is_none());
    }

    #[test]
    fn roundtrips_system_theme_and_skin_preferences() {
        let settings = Settings {
            theme: "system".into(),
            light_skin: "github-light".into(),
            dark_skin: "tokyo-night".into(),
            ..Settings::default()
        };
        let value = serde_json::to_value(&settings).unwrap();
        assert_eq!(value["theme"], "system");
        assert_eq!(value["lightSkin"], "github-light");
        assert_eq!(value["darkSkin"], "tokyo-night");
        let decoded: Settings = serde_json::from_value(value).unwrap();
        assert_eq!(decoded, settings);

        let legacy: Settings = serde_json::from_str(r#"{"theme":"light"}"#).unwrap();
        assert_eq!(legacy.theme, "light");
        assert!(legacy.light_skin.is_empty());
        assert!(legacy.dark_skin.is_empty());
        assert!(!legacy.background_session_service);
    }

    #[test]
    fn roundtrips_background_session_service_preference_and_defaults_false() {
        let defaults = Settings::default();
        assert!(!defaults.background_session_service);

        for enabled in [true, false] {
            let settings = Settings {
                background_session_service: enabled,
                ..Settings::default()
            };
            let value = serde_json::to_value(&settings).unwrap();
            assert_eq!(value["backgroundSessionService"], enabled);
            let decoded: Settings = serde_json::from_value(value).unwrap();
            assert_eq!(decoded.background_session_service, enabled);
        }
    }

    #[test]
    fn roundtrips_port_forward_rules_and_defaults_empty_for_legacy_configs() {
        let legacy: LegacyConfigState = serde_json::from_str(r#"{"connections":[]}"#).unwrap();
        assert!(legacy.port_forwards.is_empty());
        assert!(legacy.connection_groups.is_empty());

        let local_rule = PortForwardRule {
            id: "pf-1".into(),
            scope: PortForwardScope::Private,
            connection_id: "conn-1".into(),
            group: String::new(),
            name: "Vite dev".into(),
            direction: PortForwardDirection::Local,
            kind: PortForwardKind::Fixed,
            local_host: "127.0.0.1".into(),
            local_port: 3000,
            remote_host: "127.0.0.1".into(),
            remote_port: 3000,
            auto_start: true,
            open_browser: true,
        };
        let remote_rule = PortForwardRule {
            id: "pf-remote".into(),
            scope: PortForwardScope::Shared,
            connection_id: String::new(),
            group: "生产环境".into(),
            name: "Webhook".into(),
            direction: PortForwardDirection::Remote,
            kind: PortForwardKind::Fixed,
            local_host: "127.0.0.1".into(),
            local_port: 9000,
            remote_host: "127.0.0.1".into(),
            remote_port: 19000,
            auto_start: false,
            open_browser: false,
        };
        let state = LegacyConfigState {
            connection_groups: vec!["生产环境".into()],
            port_forwards: vec![local_rule.clone(), remote_rule.clone()],
            ..LegacyConfigState::default()
        };
        let encoded = serde_json::to_value(&state).unwrap();
        assert_eq!(encoded["connectionGroups"][0], "生产环境");
        assert_eq!(encoded["portForwards"][0]["scope"], "private");
        assert_eq!(encoded["portForwards"][0]["connectionId"], "conn-1");
        assert!(encoded["portForwards"][0].get("group").is_none());
        assert_eq!(encoded["portForwards"][0]["direction"], "local");
        assert_eq!(encoded["portForwards"][0]["localPort"], 3000);
        assert_eq!(encoded["portForwards"][0]["autoStart"], true);
        assert_eq!(encoded["portForwards"][0]["openBrowser"], true);
        assert_eq!(encoded["portForwards"][1]["scope"], "shared");
        assert_eq!(encoded["portForwards"][1]["group"], "生产环境");
        assert!(encoded["portForwards"][1].get("connectionId").is_none());
        assert_eq!(encoded["portForwards"][1]["direction"], "remote");

        let decoded: LegacyConfigState = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded.connection_groups, vec!["生产环境".to_string()]);
        assert_eq!(decoded.port_forwards, vec![local_rule, remote_rule]);

        let partial: PortForwardRule = serde_json::from_str(
            r#"{"id":"pf-2","connectionId":"conn-1","localPort":8080,"remotePort":80}"#,
        )
        .unwrap();
        assert_eq!(partial.scope, PortForwardScope::Private);
        assert!(partial.group.is_empty());
        assert_eq!(partial.direction, PortForwardDirection::Local);
        assert_eq!(partial.local_host, "127.0.0.1");
        assert_eq!(partial.remote_host, "127.0.0.1");
        assert!(!partial.auto_start);
        assert!(!partial.open_browser);
        assert_eq!(partial.kind, PortForwardKind::Fixed);

        let socks: PortForwardRule = serde_json::from_str(
            r#"{"id":"pf-socks","connectionId":"conn-1","direction":"remote","kind":"socks5","remoteHost":"127.0.0.1","remotePort":1080}"#,
        )
        .unwrap();
        assert_eq!(socks.kind, PortForwardKind::Socks5);
        let encoded_socks = serde_json::to_value(&socks).unwrap();
        assert_eq!(encoded_socks["kind"], "socks5");
        assert_eq!(encoded_socks["direction"], "remote");
        let decoded_socks: PortForwardRule = serde_json::from_value(encoded_socks).unwrap();
        assert_eq!(decoded_socks, socks);
    }

    #[test]
    fn roundtrips_jump_host_fields_and_defaults_on_legacy_configs() {
        let legacy: LegacyConfigState =
            serde_json::from_str(r#"{"connections":[{"id":"c1","name":"Web"}]}"#).unwrap();
        assert_eq!(legacy.connections[0].jump_mode, JumpHostMode::Inherit);
        assert!(legacy.connections[0].jump_host_id.is_empty());
        assert!(legacy.group_jump_hosts.is_empty());

        let legacy_encoded = serde_json::to_value(&legacy).unwrap();
        assert!(legacy_encoded["connections"][0].get("jumpMode").is_none());
        assert!(legacy_encoded["connections"][0].get("jumpHostId").is_none());
        assert!(legacy_encoded.get("groupJumpHosts").is_none());

        let conn_direct = Connection {
            id: "c-bastion".into(),
            name: "Bastion".into(),
            jump_mode: JumpHostMode::Direct,
            ..Connection::default()
        };
        let conn_custom = Connection {
            id: "c-db".into(),
            name: "DB".into(),
            jump_mode: JumpHostMode::Custom,
            jump_host_id: "c-bastion".into(),
            ..Connection::default()
        };
        let mut group_jump_hosts = BTreeMap::new();
        group_jump_hosts.insert("生产环境".into(), "c-bastion".into());
        let state = LegacyConfigState {
            connections: vec![conn_direct.clone(), conn_custom.clone()],
            group_jump_hosts,
            ..LegacyConfigState::default()
        };

        let encoded = serde_json::to_value(&state).unwrap();
        assert_eq!(encoded["connections"][0]["jumpMode"], "direct");
        assert!(encoded["connections"][0].get("jumpHostId").is_none());
        assert_eq!(encoded["connections"][1]["jumpMode"], "custom");
        assert_eq!(encoded["connections"][1]["jumpHostId"], "c-bastion");
        assert_eq!(encoded["groupJumpHosts"]["生产环境"], "c-bastion");

        let decoded: LegacyConfigState = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded.connections[0].jump_mode, JumpHostMode::Direct);
        assert_eq!(decoded.connections[1].jump_mode, JumpHostMode::Custom);
        assert_eq!(decoded.connections[1].jump_host_id, "c-bastion");
        assert_eq!(
            decoded.group_jump_hosts.get("生产环境").map(String::as_str),
            Some("c-bastion")
        );
    }
}
