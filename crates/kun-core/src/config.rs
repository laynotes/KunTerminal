mod connection_change;
pub use connection_change::ConnectionChange;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use kun_proto::{
    AIProviderSettings, AiApiProvider, CommandState, Connection, CustomCommand, JumpHostMode,
    LegacyConfigState, PortForwardDirection, PortForwardRule, PortForwardScope, Settings,
};
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::jump::{
    JumpChainError, is_ssh_capable, resolve_jump_chain, would_create_cycle_for_connection,
    would_create_cycle_for_group,
};
use crate::secrets::{
    ENCRYPTED_SECRET_PREFIX, decrypt_secret, encrypt_plaintext, encrypt_secret,
    redact_command_secrets, redact_connection, redact_settings, resolve_connection_secrets,
};
use crate::session::CoreError;

static CONFIG_WRITE_LOCK: Mutex<()> = Mutex::new(());

fn lock_config() -> Result<MutexGuard<'static, ()>, CoreError> {
    CONFIG_WRITE_LOCK.lock().map_err(|_| CoreError::Internal("配置写入锁不可用".into()))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupMutationResult {
    pub groups: Vec<String>,
    pub connections: Vec<Connection>,
    pub port_forwards: Vec<PortForwardRule>,
    pub group_jump_hosts: BTreeMap<String, String>,
}

#[derive(Debug, Clone)]
pub struct ConfigLoadResult {
    pub path: PathBuf,
    pub loaded_from_disk: bool,
    pub state: LegacyConfigState,
    pub warning: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ConfigStore {
    path: PathBuf,
}

/// A single saved SSH profile and its current route. Contains credentials.
pub struct SavedSshRoute {
    pub target: Connection,
    pub hops: Vec<Connection>,
    pub keepalive: i32,
    pub port_forwards: Vec<PortForwardRule>,
}

impl ConfigStore {
    pub fn default_store() -> Self {
        let base = dirs::config_dir().unwrap_or_else(|| PathBuf::from("."));
        Self {
            path: base.join("KunTerminal").join("config.json"),
        }
    }

    pub fn at(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn config_dir(&self) -> &Path {
        self.path.parent().unwrap_or_else(|| Path::new("."))
    }

    /// Reads existing `KunTerminal/config.json` in read-only mode so legacy Go configurations
    /// are never modified or overwritten on startup. Returns redacted credentials.
    pub fn load_readonly(&self) -> ConfigLoadResult {
        if !self.path.exists() {
            return ConfigLoadResult {
                path: self.path.clone(),
                loaded_from_disk: false,
                state: default_state(),
                warning: None,
            };
        }

        let raw = match fs::read_to_string(&self.path) {
            Ok(content) => content,
            Err(err) => {
                return ConfigLoadResult {
                    path: self.path.clone(),
                    loaded_from_disk: false,
                    state: default_state(),
                    warning: Some(format!("failed to read config.json: {err}")),
                };
            }
        };

        let mut parsed: LegacyConfigState = match serde_json::from_str(&raw) {
            Ok(state) => state,
            Err(err) => {
                return ConfigLoadResult {
                    path: self.path.clone(),
                    loaded_from_disk: false,
                    state: default_state(),
                    warning: Some(format!("failed to parse legacy config.json: {err}")),
                };
            }
        };

        parsed.settings = normalize_settings(parsed.settings);
        parsed.settings = redact_settings(parsed.settings);
        redact_command_secrets(&mut parsed.commands);
        parsed.connections = parsed
            .connections
            .into_iter()
            .map(redact_connection)
            .collect();

        ConfigLoadResult {
            path: self.path.clone(),
            loaded_from_disk: true,
            state: parsed,
            warning: None,
        }
    }

    fn read_raw_state_or_default(&self) -> Result<Map<String, Value>, CoreError> {
        match fs::read_to_string(&self.path) {
            Ok(raw) => serde_json::from_str(&raw)
                .map_err(|err| CoreError::Internal(format!("解析配置文件失败: {err}"))),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                encode_object(default_state())
            }
            Err(err) => Err(CoreError::Internal(format!("读取配置文件失败: {err}"))),
        }
    }

    fn write_raw_state(&self, state: &Map<String, Value>) -> Result<(), CoreError> {
        let dir = self.config_dir();
        fs::create_dir_all(dir)
            .map_err(|err| CoreError::Internal(format!("创建配置目录失败: {err}")))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
        }

        let serialized = serde_json::to_string_pretty(state)
            .map_err(|err| CoreError::Internal(format!("序列化配置失败: {err}")))?;

        let tmp_path = self.path.with_extension("json.tmp");
        {
            let mut file = OpenOptions::new()
                .create(true)
                .truncate(true)
                .write(true)
                .open(&tmp_path)
                .map_err(|err| CoreError::Internal(format!("打开临时配置失败: {err}")))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = file.set_permissions(fs::Permissions::from_mode(0o600));
            }
            file.write_all(serialized.as_bytes())
                .map_err(|err| CoreError::Internal(format!("写入临时配置失败: {err}")))?;
            file.flush()
                .map_err(|err| CoreError::Internal(format!("刷新临时配置失败: {err}")))?;
        }
        fs::rename(&tmp_path, &self.path)
            .map_err(|err| CoreError::Internal(format!("更新配置文件失败: {err}")))?;
        Ok(())
    }

    /// Reads a raw (decrypted) connection by id from disk without mutating the file.
    pub fn read_connection_with_secrets(&self, id: &str) -> Option<Connection> {
        let raw = fs::read_to_string(&self.path).ok()?;
        let parsed: LegacyConfigState = serde_json::from_str(&raw).ok()?;
        let mut conn = parsed.connections.into_iter().find(|c| c.id == id)?;
        let dir = self.config_dir();
        conn.password = decrypt_secret(dir, &conn.password).unwrap_or_default();
        conn.passphrase = decrypt_secret(dir, &conn.passphrase).unwrap_or_default();
        Some(conn)
    }

    /// Resolves any omitted password/passphrase from stored secrets on disk (without mutating disk).
    pub fn resolve_connection_with_secrets(&self, conn: Connection) -> Connection {
        if conn.id.trim().is_empty() {
            return conn;
        }
        let stored = self.read_connection_with_secrets(&conn.id);
        resolve_connection_secrets(conn, stored.as_ref())
    }

    /// Resolves target secrets together with its ordered ProxyJump chain (outermost-first),
    /// decrypting stored passwords and key passphrases for every jump hop.
    pub fn resolve_ssh_route_with_secrets(
        &self,
        conn: Connection,
    ) -> Result<(Connection, Vec<Connection>), CoreError> {
        let disk = self.ssh_snapshot()?;
        let saved = disk
            .connections
            .iter()
            .find(|it| !conn.id.is_empty() && it.id == conn.id);
        let stored = saved.cloned().map(|mut c| {
            c.password = decrypt_secret(self.config_dir(), &c.password).unwrap_or_default();
            c.passphrase = decrypt_secret(self.config_dir(), &c.passphrase).unwrap_or_default();
            c
        });
        self.resolve_route(resolve_connection_secrets(conn, stored.as_ref()), &disk)
    }

    /// Check the endpoint and opt-in in the same snapshot as its credentials.
    /// A second window may edit a profile between disconnect and retry.
    pub fn saved_ssh_route(
        &self,
        expected: &Connection,
        auto_retry: bool,
    ) -> Result<SavedSshRoute, CoreError> {
        let disk = self.ssh_snapshot()?;
        let mut target = disk.connections.iter().find(|c| {
            !expected.id.is_empty() && c.id == expected.id && is_ssh_capable(c)
                && c.host == expected.host && c.port == expected.port && c.username == expected.username
                && (!auto_retry || (c.auto_reconnect.unwrap_or(disk.settings.ssh_reconnect.enabled)
                    && c.login_command_id == expected.login_command_id))
        }).cloned().ok_or_else(|| CoreError::Validation("SSH 连接或自动重连设置已更改".into()))?;
        let secret = |value: &str| decrypt_secret(self.config_dir(), value)
            .map_err(|_| CoreError::Validation("无法读取 SSH 凭据".into()));
        target.password = secret(&target.password)?;
        target.passphrase = secret(&target.passphrase)?;
        let (target, hops) = self.resolve_route(target, &disk)?;
        Ok(SavedSshRoute {
            target,
            hops,
            keepalive: normalize_settings(disk.settings).keepalive,
            port_forwards: disk.port_forwards,
        })
    }

    fn ssh_snapshot(&self) -> Result<LegacyConfigState, CoreError> {
        match fs::read_to_string(&self.path) {
            Ok(raw) => serde_json::from_str(&raw)
                .map_err(|err| CoreError::Internal(format!("解析配置文件失败: {err}"))),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                Ok(LegacyConfigState::default())
            }
            Err(err) => Err(CoreError::Internal(format!("读取配置文件失败: {err}"))),
        }
    }

    fn resolve_route(
        &self,
        resolved_target: Connection,
        disk: &LegacyConfigState,
    ) -> Result<(Connection, Vec<Connection>), CoreError> {
        let chain = resolve_jump_chain(&resolved_target, &disk.connections, &disk.group_jump_hosts)
            .map_err(|err| CoreError::Validation(err.to_user_message()))?;
        let dir = self.config_dir();
        let mut hops = Vec::with_capacity(chain.hops.len());
        for mut hop in chain.hops {
            hop.password = decrypt_secret(dir, &hop.password)
                .map_err(|err| CoreError::Internal(format!("解密跳板机凭据失败: {err}")))?;
            hop.passphrase = decrypt_secret(dir, &hop.passphrase)
                .map_err(|err| CoreError::Internal(format!("解密跳板机凭据失败: {err}")))?;
            hops.push(hop);
        }
        Ok((resolved_target, hops))
    }

    /// Saves the theme preference while preserving the rest of the raw config.
    pub fn save_theme(&self, theme: &str) -> Result<(), CoreError> {
        if !matches!(theme, "dark" | "light" | "system") {
            return Err(CoreError::Validation(
                "主题必须为 dark、light 或 system".to_string(),
            ));
        }
        self.save_preferences(
            &Settings {
                theme: theme.to_owned(),
                ..Settings::default()
            },
            &["theme"],
        )?;
        Ok(())
    }

    /// Saves the appearance mode and independent light/dark skins while preserving unrelated config fields.
    pub fn save_appearance(
        &self,
        theme: &str,
        light_skin: &str,
        dark_skin: &str,
    ) -> Result<(), CoreError> {
        let theme = theme.trim();
        let light_skin = light_skin.trim();
        let dark_skin = dark_skin.trim();
        if !matches!(theme, "dark" | "light" | "system") {
            return Err(CoreError::Validation(
                "主题必须为 dark、light 或 system".to_string(),
            ));
        }
        let valid_slug = |slug: &str| {
            slug.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        };
        if !valid_slug(light_skin) || !valid_slug(dark_skin) {
            return Err(CoreError::Validation("皮肤标识无效。".to_string()));
        }
        self.save_preferences(
            &Settings {
                theme: theme.to_owned(),
                light_skin: light_skin.to_owned(),
                dark_skin: dark_skin.to_owned(),
                ..Settings::default()
            },
            &["theme", "lightSkin", "darkSkin"],
        )?;
        Ok(())
    }

    pub fn save_preferences(&self, preferences: &Settings, fields: &[&str]) -> Result<Settings, CoreError> {
        let _lock = lock_config()?;
        let mut state = self.read_raw_state_or_default()?;
        let settings = state
            .entry("settings")
            .or_insert_with(|| Value::Object(Map::new()))
            .as_object_mut()
            .ok_or_else(|| CoreError::Internal("配置中的 settings 必须为对象".to_string()))?;
        let encoded = encode_object(normalize_settings(preferences.clone()))?;
        for &field in fields {
            // Empty values are omitted by serde; still persist clearing a map.
            if field == "keybindings" && encoded.get(field).is_none() {
                settings.insert(field.to_owned(), Value::Object(Map::new()));
                continue;
            }
            if let Some(value) = encoded.get(field).filter(|_| field != "ai") {
                settings.insert(field.to_owned(), value.clone());
            }
        }
        let parsed = serde_json::from_value::<LegacyConfigState>(Value::Object(state.clone()))
            .map_err(|err| CoreError::Internal(format!("解析配置文件失败: {err}")))?;
        self.write_raw_state(&state)?;
        Ok(redact_settings(normalize_settings(parsed.settings)))
    }

    /// Only the runner should receive decrypted steps. Editors use the redacted state.
    pub fn read_command_with_secrets(&self, id: &str) -> Result<CustomCommand, CoreError> {
        self.resolve_command(&self.read_raw_state_or_default()?, id)
    }

    /// Check the binding and resolve its command from the same snapshot. An open pane
    /// may still hold an old profile after its target or automatic command changed.
    pub fn read_login_command_with_secrets(
        &self,
        conn: &Connection,
    ) -> Result<Option<CustomCommand>, CoreError> {
        if conn.id.trim().is_empty()
            || conn.login_command_id.trim().is_empty()
            || !is_ssh_capable(conn)
        {
            return Ok(None);
        }
        let raw = self.read_raw_state_or_default()?;
        let stored = parse_raw_connections(&raw)?;
        let Some(saved) = stored.iter().find(|saved| saved.id == conn.id) else {
            return Ok(None);
        };
        if !is_ssh_capable(saved)
            || saved.host != conn.host
            || saved.port != conn.port
            || saved.username != conn.username
            || saved.login_command_id != conn.login_command_id
        {
            return Ok(None);
        }
        self.resolve_command(&raw, &saved.login_command_id)
            .map(Some)
    }

    fn resolve_command(
        &self,
        raw: &Map<String, Value>,
        id: &str,
    ) -> Result<CustomCommand, CoreError> {
        let mut command = parse_commands(raw)?
            .commands
            .into_iter()
            .find(|command| !id.trim().is_empty() && command.id == id)
            .ok_or_else(|| CoreError::Validation("找不到指定的快捷命令".into()))?;
        for step in command.steps.iter_mut().filter(|step| step.secret) {
            if !step.send.starts_with(ENCRYPTED_SECRET_PREFIX) {
                return Err(CoreError::Validation("请重新设置快捷命令密码".into()));
            }
            step.send = decrypt_secret(self.config_dir(), &step.send)
                .map_err(|_| CoreError::Internal("解密快捷命令密码失败".into()))?;
        }
        Ok(command)
    }

    pub fn update_commands(
        &self,
        edit: impl FnOnce(&mut CommandState),
    ) -> Result<CommandState, CoreError> {
        let _lock = lock_config()?;
        let mut raw = self.read_raw_state_or_default()?;
        let stored = parse_commands(&raw)?;
        let mut commands = stored.clone();
        redact_command_secrets(&mut commands);
        edit(&mut commands);
        for alias in &mut commands.aliases {
            kun_proto::normalize_alias(alias);
        }
        commands.validate_aliases().map_err(CoreError::Validation)?;
        for command in &mut commands.commands {
            if command.steps.is_empty() {
                continue;
            }
            command.command.clear();
            let prior = stored.commands.iter().find(|old| old.id == command.id);
            let mut ids = HashSet::new();
            for step in &mut command.steps {
                if command.id.trim().is_empty()
                    || step.id.trim().is_empty()
                    || !ids.insert(&step.id)
                {
                    return Err(CoreError::Validation("快捷命令步骤标识无效".into()));
                }
                if !step.secret {
                    continue;
                }
                // A masked field left blank preserves only its own saved ciphertext,
                // even after inserting or reordering steps.
                step.send = if step.send.is_empty() {
                    prior
                        .and_then(|old| old.steps.iter().find(|s| s.id == step.id && s.secret))
                        .filter(|s| s.send.starts_with(ENCRYPTED_SECRET_PREFIX))
                        .ok_or_else(|| CoreError::Validation("请填写快捷命令密码".into()))?
                        .send
                        .clone()
                } else {
                    encrypt_plaintext(self.config_dir(), &step.send)
                        .map_err(|_| CoreError::Internal("加密快捷命令密码失败".into()))?
                };
            }
        }
        let remaining: HashSet<_> = commands.commands.iter().map(|c| c.id.as_str()).collect();
        if let Some(connections) = raw.get_mut("connections").and_then(Value::as_array_mut) {
            for conn in connections.iter_mut().filter_map(Value::as_object_mut) {
                if let Some(id) = conn.get("loginCommandId").and_then(Value::as_str)
                    && !remaining.contains(id)
                    && stored.commands.iter().any(|old| old.id == id)
                {
                    conn.remove("loginCommandId");
                }
            }
        }
        let entry = raw
            .entry("commands")
            .or_insert_with(|| Value::Object(Map::new()));
        let mut fields = entry.as_object().cloned().unwrap_or_default();
        fields.extend(encode_object(&commands)?);
        *entry = Value::Object(fields);
        self.write_raw_state(&raw)?;
        redact_command_secrets(&mut commands);
        Ok(commands)
    }

    pub fn update_port_forwards(
        &self,
        edit: impl FnOnce(&mut Vec<PortForwardRule>),
    ) -> Result<Vec<PortForwardRule>, CoreError> {
        let _lock = lock_config()?;
        let mut raw = self.read_raw_state_or_default()?;
        let parsed: LegacyConfigState = serde_json::from_value(Value::Object(raw.clone()))
            .map_err(|err| CoreError::Internal(format!("读取端口转发配置失败: {err}")))?;
        let mut rules = parsed.port_forwards;
        edit(&mut rules);
        for rule in &mut rules {
            rule.id = rule.id.trim().to_string();
            rule.connection_id = rule.connection_id.trim().to_string();
            rule.group = rule.group.trim().to_string();
            match rule.scope {
                PortForwardScope::Private => rule.group.clear(),
                PortForwardScope::Shared => rule.connection_id.clear(),
            }
            rule.name = rule.name.trim().to_string();
            rule.local_host = rule.local_host.trim().to_string();
            if rule.local_host.is_empty() {
                rule.local_host = "127.0.0.1".to_string();
            }
            rule.remote_host = rule.remote_host.trim().to_string();
            if rule.remote_host.is_empty() {
                rule.remote_host = "127.0.0.1".to_string();
            }
            if rule.direction == PortForwardDirection::Remote {
                rule.open_browser = false;
            }
        }
        if rules.is_empty() {
            raw.remove("portForwards");
        } else {
            let encoded = serde_json::to_value(&rules)
                .map_err(|err| CoreError::Internal(format!("序列化端口转发配置失败: {err}")))?;
            raw.insert("portForwards".to_string(), encoded);
        }
        self.write_raw_state(&raw)?;
        Ok(rules)
    }

    pub fn load_ai_provider(&self) -> Result<AIProviderSettings, CoreError> {
        let state: LegacyConfigState =
            serde_json::from_value(Value::Object(self.read_raw_state_or_default()?))
                .map_err(|err| CoreError::Internal(format!("读取 AI 配置失败：{err}")))?;
        let mut provider = state.settings.ai;
        if provider.mode.trim().eq_ignore_ascii_case("openai") {
            provider.openai_api_key = decrypt_secret(self.config_dir(), &provider.openai_api_key)
                .map_err(|err| CoreError::Internal(format!("无法读取已保存的 API Key：{err}")))?;
            for entry in &mut provider.providers {
                entry.api_key = decrypt_secret(self.config_dir(), &entry.api_key)
                    .map_err(|err| CoreError::Internal(format!("无法读取已保存的 API Key：{err}")))?;
                if entry.id == "default-openai"
                    && entry.api_key.trim().is_empty()
                    && !provider.openai_api_key.trim().is_empty()
                {
                    entry.api_key = provider.openai_api_key.clone();
                }
            }
        } else {
            provider.openai_api_key.clear();
            for entry in &mut provider.providers {
                entry.api_key.clear();
            }
        }
        Ok(provider)
    }

    pub fn load_api_provider_by_id(&self, id: &str) -> Result<Option<AiApiProvider>, CoreError> {
        let state: LegacyConfigState =
            serde_json::from_value(Value::Object(self.read_raw_state_or_default()?))
                .map_err(|err| CoreError::Internal(format!("读取 AI 配置失败：{err}")))?;
        let provider = state.settings.ai;
        let legacy_key = decrypt_secret(self.config_dir(), &provider.openai_api_key)
            .map_err(|err| CoreError::Internal(format!("无法读取已保存的 API Key：{err}")))?;
        if let Some(mut entry) = provider.providers.into_iter().find(|item| item.id == id) {
            entry.api_key = decrypt_secret(self.config_dir(), &entry.api_key)
                .map_err(|err| CoreError::Internal(format!("无法读取已保存的 API Key：{err}")))?;
            if entry.id == "default-openai"
                && entry.api_key.trim().is_empty()
                && !legacy_key.trim().is_empty()
            {
                entry.api_key = legacy_key;
            }
            return Ok(Some(entry));
        }
        if id == "default-openai"
            && (!provider.openai_base_url.trim().is_empty()
                || !legacy_key.trim().is_empty()
                || !provider.openai_model.trim().is_empty()
                || !provider.openai_models.is_empty())
        {
            return Ok(Some(AiApiProvider {
                id: "default-openai".to_owned(),
                name: "OpenAI".to_owned(),
                kind: "openai".to_owned(),
                base_url: provider.openai_base_url,
                api_key: legacy_key,
                models: provider.openai_models,
                multi_modal: provider.openai_multi_modal,
            }));
        }
        Ok(None)
    }

    pub fn save_ai_provider(&self, mut provider: AIProviderSettings) -> Result<AIProviderSettings, CoreError> {
        let _lock = lock_config()?;
        let mut state = self.read_raw_state_or_default()?;
        let settings = state
            .entry("settings")
            .or_insert_with(|| Value::Object(Map::new()))
            .as_object_mut()
            .ok_or_else(|| CoreError::Internal("配置中的 settings 必须为对象".into()))?;
        let ai = settings
            .entry("ai")
            .or_insert_with(|| Value::Object(Map::new()));
        let mut fields = ai.as_object().cloned().unwrap_or_default();
        let legacy_key = fields
            .get("openAIAPIKey")
            .or_else(|| fields.get("openaiApiKey"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        if provider.openai_api_key.trim().is_empty() {
            provider.openai_api_key = legacy_key.clone();
        }
        provider.openai_api_key = encrypt_secret(self.config_dir(), provider.openai_api_key.trim())
            .map_err(|err| CoreError::Internal(format!("无法加密 API Key：{err}")))?;

        let existing_keys: HashMap<String, String> = fields
            .get("providers")
            .cloned()
            .and_then(|value| serde_json::from_value::<Vec<AiApiProvider>>(value).ok())
            .unwrap_or_default()
            .into_iter()
            .filter(|entry| !entry.id.trim().is_empty() && !entry.api_key.trim().is_empty())
            .map(|entry| (entry.id, entry.api_key))
            .collect();

        for entry in &mut provider.providers {
            if entry.id.trim().is_empty() {
                entry.id = Uuid::new_v4().to_string();
            }
            if entry.api_key.trim().is_empty() {
                if let Some(saved) = existing_keys.get(&entry.id) {
                    entry.api_key = saved.clone();
                } else if entry.id == "default-openai" && !legacy_key.trim().is_empty() {
                    entry.api_key = legacy_key.clone();
                }
            }
            entry.api_key = encrypt_secret(self.config_dir(), entry.api_key.trim())
                .map_err(|err| CoreError::Internal(format!("无法加密 API Key：{err}")))?;
        }

        for alias in [
            "openaiApiKey",
            "openaiBaseUrl",
            "openaiModel",
            "openaiModels",
            "openaiMultiModal",
            "openAIAPIKey",
            "openAIModels",
            "localModel",
            "reasoningEffort",
            "providers",
            "activeProviderId",
        ] {
            fields.remove(alias);
        }
        fields.extend(encode_object(&provider)?);
        *ai = Value::Object(fields);
        self.write_raw_state(&state)?;
        provider.openai_api_key.clear();
        for entry in &mut provider.providers {
            entry.api_key.clear();
        }
        Ok(provider)
    }

    pub fn update_ai_records(&self, collection: AiCollection, edit: impl FnOnce(&mut Vec<Value>)) -> Result<(), CoreError> {
        let _lock = lock_config()?;
        let mut state = self.read_raw_state_or_default()?;
        let value = state.entry(collection.key()).or_insert_with(|| Value::Array(Vec::new()));
        if value.is_null() { *value = Value::Array(Vec::new()); }
        let items = value.as_array_mut().ok_or_else(|| CoreError::Internal("AI 配置集合必须为数组。".into()))?;
        edit(items);
        self.write_raw_state(&state)
    }

    /// Saves or updates a connection, preserving unrelated fields and encrypting secrets with `enc:v1:`.
    pub fn save_connection(&self, mut conn: Connection) -> Result<Connection, CoreError> {
        conn.name = conn.name.trim().to_string();
        conn.host = conn.host.trim().to_string();
        conn.username = conn.username.trim().to_string();
        conn.group = conn.group.trim().to_string();
        conn.private_key_path = conn.private_key_path.trim().to_string();
        conn.private_key_name = conn.private_key_name.trim().to_string();
        conn.jump_host_id = conn.jump_host_id.trim().to_string();
        conn.login_command_id = conn.login_command_id.trim().to_string();

        if conn.name.is_empty() || conn.host.is_empty() || conn.username.is_empty() {
            return Err(CoreError::Validation(
                "别名、主机和用户名不能为空".to_string(),
            ));
        }
        if conn.port <= 0 || conn.port > 65535 {
            conn.port = 22;
        }
        if conn.protocol.trim().is_empty() {
            conn.protocol = if conn.port == 21 {
                "ftp".to_string()
            } else {
                "ssh".to_string()
            };
        }
        if !is_ssh_capable(&conn) {
            conn.jump_mode = JumpHostMode::Direct;
            conn.jump_host_id.clear();
            conn.login_command_id.clear();
            conn.auto_reconnect = None;
        } else if conn.jump_mode != JumpHostMode::Custom {
            conn.jump_host_id.clear();
        }
        if conn.auth_type != "key" {
            conn.auth_type = "password".to_string();
        }
        if conn.os_type.trim().is_empty() {
            conn.os_type = "auto".to_string();
        }
        if conn.status.trim().is_empty() {
            conn.status = "disconnected".to_string();
        }

        let _lock = lock_config()?;
        let mut state = self.read_raw_state_or_default()?;
        if conn.id.trim().is_empty() {
            conn.id = format!("conn-{}", Uuid::new_v4());
        }
        let existing_conns = parse_raw_connections(&state)?;
        let group_jumps = read_group_jump_hosts(&state);
        if !conn.login_command_id.is_empty()
            && !parse_commands(&state)?
                .commands
                .iter()
                .any(|c| c.id == conn.login_command_id)
        {
            return Err(CoreError::Validation("找不到指定的快捷命令".into()));
        }
        if is_ssh_capable(&conn) {
            match conn.jump_mode {
                JumpHostMode::Custom => {
                    if conn.jump_host_id.is_empty() {
                        return Err(CoreError::Validation(
                            "指定跳板机模式下请选择跳板主机".into(),
                        ));
                    }
                    if conn.jump_host_id == conn.id {
                        return Err(CoreError::Validation(
                            "不能将当前连接设为自身的跳板机".into(),
                        ));
                    }
                    let Some(jump_host) =
                        existing_conns.iter().find(|c| c.id.trim() == conn.jump_host_id)
                    else {
                        return Err(CoreError::Validation(
                            "找不到指定的跳板机连接".into(),
                        ));
                    };
                    if !is_ssh_capable(jump_host) {
                        return Err(CoreError::Validation(
                            "跳板机必须是 SSH 协议连接，不支持 FTP".into(),
                        ));
                    }
                    if would_create_cycle_for_connection(
                        &conn,
                        &conn.jump_host_id,
                        &existing_conns,
                        &group_jumps,
                    ) {
                        return Err(CoreError::Validation(
                            "跳板机引用不能构成循环".into(),
                        ));
                    }
                }
                JumpHostMode::Inherit if !conn.group.is_empty() && group_jumps.contains_key(&conn.group) => {
                    let mut sim = existing_conns;
                    if let Some(slot) = sim.iter_mut().find(|c| c.id == conn.id) {
                        *slot = conn.clone();
                    } else {
                        sim.push(conn.clone());
                    }
                    if matches!(
                        resolve_jump_chain(&conn, &sim, &group_jumps),
                        Err(JumpChainError::Cycle(_) | JumpChainError::TooDeep(_))
                    ) {
                        return Err(CoreError::Validation(
                            "跳板机引用不能构成循环".into(),
                        ));
                    }
                }
                _ => {}
            }
        }
        let connections = raw_connections(&mut state)?;
        let dir = self.config_dir();

        let slot = connections
            .iter_mut()
            .find(|item| connection_id(item) == Some(&conn.id));
        if let Some(existing) = slot.as_deref() {
            if conn.password.is_empty() {
                conn.password = existing["password"].as_str().unwrap_or_default().to_owned();
            }
            if conn.passphrase.is_empty() {
                conn.passphrase = existing["passphrase"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned();
            }
            if conn.last_connected.is_empty() {
                conn.last_connected = existing["lastConnected"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned();
            }
        }

        if !conn.password.is_empty() {
            conn.password = encrypt_secret(dir, &conn.password)
                .map_err(|err| CoreError::Internal(format!("加密密码失败: {err}")))?;
        }
        if !conn.passphrase.is_empty() {
            conn.passphrase = encrypt_secret(dir, &conn.passphrase)
                .map_err(|err| CoreError::Internal(format!("加密口令失败: {err}")))?;
        }

        let fields = encode_object(&conn)?;
        if let Some(existing) = slot.and_then(Value::as_object_mut) {
            for field in [
                "password",
                "passphrase",
                "privateKeyPath",
                "privateKeyName",
                "jumpMode",
                "jumpHostId",
                "loginCommandId",
                "autoReconnect",
            ] {
                existing.remove(field);
            }
            existing.extend(fields);
        } else {
            connections.push(Value::Object(fields));
        }

        self.write_raw_state(&state)?;
        Ok(redact_connection(conn))
    }

    pub fn set_group_jump_host(
        &self,
        group: &str,
        jump_host_id: Option<&str>,
    ) -> Result<BTreeMap<String, String>, CoreError> {
        let group = group.trim();
        if group.is_empty() {
            return Err(CoreError::Validation("默认分组不支持设置默认跳板机".into()));
        }
        let _lock = lock_config()?;
        let mut state = self.read_raw_state_or_default()?;
        let connections = parse_raw_connections(&state)?;
        let mut group_jumps = read_group_jump_hosts(&state);
        let jump_id = jump_host_id.map(str::trim).filter(|s| !s.is_empty());

        if let Some(id) = jump_id {
            let Some(jump_host) = connections.iter().find(|c| c.id.trim() == id) else {
                return Err(CoreError::Validation("找不到指定的跳板机连接".into()));
            };
            if !is_ssh_capable(jump_host) {
                return Err(CoreError::Validation(
                    "跳板机必须是 SSH 协议连接，不支持 FTP".into(),
                ));
            }
            if would_create_cycle_for_group(group, id, &connections, &group_jumps) {
                return Err(CoreError::Validation(
                    "将该连接设为分组默认跳板机会形成循环引用".into(),
                ));
            }
            group_jumps.insert(group.to_owned(), id.to_owned());
            let mut groups = read_connection_groups(&state);
            if !groups.iter().any(|existing| existing == group) {
                groups.push(group.to_owned());
                write_connection_groups(&mut state, &groups);
            }
        } else {
            group_jumps.remove(group);
        }

        write_group_jump_hosts(&mut state, &group_jumps);
        self.write_raw_state(&state)?;
        Ok(group_jumps)
    }

    pub fn add_connection_group(&self, name: &str) -> Result<Vec<String>, CoreError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(CoreError::Validation("分组名称不能为空".into()));
        }
        let _lock = lock_config()?;
        let mut state = self.read_raw_state_or_default()?;
        let mut groups = read_connection_groups(&state);
        if !groups.iter().any(|group| group == name) {
            groups.push(name.to_owned());
            write_connection_groups(&mut state, &groups);
            self.write_raw_state(&state)?;
        }
        Ok(groups)
    }

    pub fn rename_connection_group(
        &self,
        old_name: &str,
        new_name: &str,
    ) -> Result<GroupMutationResult, CoreError> {
        let old_name = old_name.trim();
        let new_name = new_name.trim();
        if old_name.is_empty() {
            return Err(CoreError::Validation("默认分组不能重命名".into()));
        }
        if new_name.is_empty() {
            return Err(CoreError::Validation("分组名称不能为空".into()));
        }
        let _lock = lock_config()?;
        let mut state = self.read_raw_state_or_default()?;
        let mut groups = Vec::new();
        for existing in read_connection_groups(&state) {
            let next = if existing == old_name {
                new_name.to_owned()
            } else {
                existing
            };
            if !groups.iter().any(|item| item == &next) {
                groups.push(next);
            }
        }
        if !groups.iter().any(|item| item == new_name) {
            groups.push(new_name.to_owned());
        }
        write_connection_groups(&mut state, &groups);

        for conn in raw_connections(&mut state)? {
            if let Some(obj) = conn.as_object_mut()
                && obj.get("group").and_then(Value::as_str).map(str::trim) == Some(old_name)
            {
                obj.insert("group".to_string(), Value::String(new_name.to_owned()));
            }
        }
        if let Some(forwards) = state.get_mut("portForwards").and_then(Value::as_array_mut) {
            for rule in forwards {
                if let Some(obj) = rule.as_object_mut()
                    && obj.get("scope").and_then(Value::as_str) == Some("shared")
                    && obj.get("group").and_then(Value::as_str).map(str::trim) == Some(old_name)
                {
                    obj.insert("group".to_string(), Value::String(new_name.to_owned()));
                }
            }
        }
        let mut group_jumps = read_group_jump_hosts(&state);
        if let Some(jump_id) = group_jumps.remove(old_name) {
            group_jumps.entry(new_name.to_owned()).or_insert(jump_id);
            write_group_jump_hosts(&mut state, &group_jumps);
        }

        self.write_raw_state(&state)?;
        let parsed: LegacyConfigState = serde_json::from_value(Value::Object(state))
            .map_err(|err| CoreError::Internal(format!("读取分组变更失败: {err}")))?;
        Ok(GroupMutationResult {
            groups,
            connections: parsed.connections.into_iter().map(redact_connection).collect(),
            port_forwards: parsed.port_forwards,
            group_jump_hosts: parsed.group_jump_hosts,
        })
    }

    pub fn delete_connection_group(&self, name: &str) -> Result<GroupMutationResult, CoreError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(CoreError::Validation("默认分组不能删除".into()));
        }
        let _lock = lock_config()?;
        let mut state = self.read_raw_state_or_default()?;
        let mut groups = read_connection_groups(&state);
        groups.retain(|group| group != name);
        write_connection_groups(&mut state, &groups);

        for conn in raw_connections(&mut state)? {
            if let Some(obj) = conn.as_object_mut()
                && obj.get("group").and_then(Value::as_str).map(str::trim) == Some(name)
            {
                obj.insert("group".to_string(), Value::String(String::new()));
            }
        }
        if let Some(forwards) = state.get_mut("portForwards").and_then(Value::as_array_mut) {
            forwards.retain(|rule| {
                let is_shared = rule.get("scope").and_then(Value::as_str) == Some("shared");
                let same_group =
                    rule.get("group").and_then(Value::as_str).map(str::trim) == Some(name);
                !(is_shared && same_group)
            });
            if forwards.is_empty() {
                state.remove("portForwards");
            }
        }
        let mut group_jumps = read_group_jump_hosts(&state);
        if group_jumps.remove(name).is_some() {
            write_group_jump_hosts(&mut state, &group_jumps);
        }

        self.write_raw_state(&state)?;
        let parsed: LegacyConfigState = serde_json::from_value(Value::Object(state))
            .map_err(|err| CoreError::Internal(format!("读取分组变更失败: {err}")))?;
        Ok(GroupMutationResult {
            groups,
            connections: parsed.connections.into_iter().map(redact_connection).collect(),
            port_forwards: parsed.port_forwards,
            group_jump_hosts: parsed.group_jump_hosts,
        })
    }

    pub fn move_connection_to_group(&self, id: &str, group: &str) -> Result<Connection, CoreError> {
        let id = id.trim();
        let target_group = group.trim().to_owned();
        if id.is_empty() {
            return Err(CoreError::Validation("找不到指定的连接配置".into()));
        }
        let _lock = lock_config()?;
        let mut state = self.read_raw_state_or_default()?;
        let updated = {
            let connections = raw_connections(&mut state)?;
            let Some(entry) = connections
                .iter_mut()
                .find(|conn| connection_id(conn) == Some(id))
                .and_then(Value::as_object_mut)
            else {
                return Err(CoreError::Validation("找不到指定的连接配置".into()));
            };
            entry.insert("group".to_string(), Value::String(target_group));
            serde_json::from_value::<Connection>(Value::Object(entry.clone()))
                .map_err(|err| CoreError::Internal(format!("读取连接配置失败: {err}")))?
        };
        self.write_raw_state(&state)?;
        Ok(redact_connection(updated))
    }

    pub fn delete_connection(&self, id: &str) -> Result<GroupMutationResult, CoreError> {
        let _lock = lock_config()?;
        let mut state = self.read_raw_state_or_default()?;
        let mut changed = false;
        {
            let connections = raw_connections(&mut state)?;
            let before = connections.len();
            connections.retain(|conn| connection_id(conn) != Some(id));
            if connections.len() != before {
                changed = true;
            }
            for conn in connections {
                if let Some(obj) = conn.as_object_mut()
                    && obj.get("jumpMode").and_then(Value::as_str) == Some("custom")
                    && obj.get("jumpHostId").and_then(Value::as_str).map(str::trim) == Some(id)
                {
                    obj.insert("jumpMode".to_string(), Value::String("direct".to_string()));
                    obj.remove("jumpHostId");
                    changed = true;
                }
            }
        }
        let mut group_jumps = read_group_jump_hosts(&state);
        let before_jumps = group_jumps.len();
        group_jumps.retain(|_, jump_id| jump_id != id);
        if group_jumps.len() != before_jumps {
            write_group_jump_hosts(&mut state, &group_jumps);
            changed = true;
        }
        if let Some(forwards) = state.get_mut("portForwards").and_then(Value::as_array_mut) {
            let before_forwards = forwards.len();
            forwards.retain(|rule| {
                let is_shared = rule.get("scope").and_then(Value::as_str) == Some("shared");
                is_shared || rule.get("connectionId").and_then(Value::as_str) != Some(id)
            });
            if forwards.len() != before_forwards {
                changed = true;
            }
            if forwards.is_empty() {
                state.remove("portForwards");
            }
        }
        if changed {
            self.write_raw_state(&state)?;
        }
        let groups = read_connection_groups(&state);
        let parsed: LegacyConfigState = serde_json::from_value(Value::Object(state))
            .map_err(|err| CoreError::Internal(format!("读取配置变更失败: {err}")))?;
        Ok(GroupMutationResult {
            groups,
            connections: parsed.connections.into_iter().map(redact_connection).collect(),
            port_forwards: parsed.port_forwards,
            group_jump_hosts: parsed.group_jump_hosts,
        })
    }

    /// Quick actions must not replace credentials, login commands or other
    /// profile changes from another window with a stale editor snapshot.
    pub fn update_connection_marks(
        &self,
        id: &str,
        edit: impl FnOnce(&mut kun_proto::ConnectionMarks),
    ) -> Result<kun_proto::ConnectionMarks, CoreError> {
        let _lock = lock_config()?;
        let mut state = self.read_raw_state_or_default()?;
        let conn = raw_connections(&mut state)?
            .iter_mut()
            .find(|entry| !id.is_empty() && connection_id(entry) == Some(id))
            .ok_or_else(|| CoreError::Validation("找不到指定的连接".into()))?;
        let mut marks = serde_json::from_value(conn.clone())
            .map_err(|err| CoreError::Internal(format!("读取连接配置失败: {err}")))?;
        edit(&mut marks);
        let fields = conn
            .as_object_mut()
            .ok_or_else(|| CoreError::Internal("连接配置必须为对象".into()))?;
        fields.extend(encode_object(marks)?);
        self.write_raw_state(&state)?;
        Ok(marks)
    }

    pub fn touch_connection(&self, id: &str, last_connected: &str) -> Result<(), CoreError> {
        if id.trim().is_empty() || !self.path.exists() {
            return Ok(());
        }
        let _lock = lock_config()?;
        let mut state = self.read_raw_state_or_default()?;
        if let Some(conn) = raw_connections(&mut state)?
            .iter_mut()
            .find(|conn| connection_id(conn) == Some(id))
        {
            conn["lastConnected"] = Value::String(last_connected.to_string());
            self.write_raw_state(&state)?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub enum AiCollection {
    Skills,
    Knowledge,
    ServerMemory,
    Tasks,
    Audit,
}

impl AiCollection {
    fn key(self) -> &'static str {
        match self {
            Self::Skills => "customAISkills",
            Self::Knowledge => "aiKnowledgeDocuments",
            Self::ServerMemory => "aiServerMemories",
            Self::Tasks => "aiTasks",
            Self::Audit => "aiAuditRecords",
        }
    }
}

fn encode_object(value: impl serde::Serialize) -> Result<Map<String, Value>, CoreError> {
    match serde_json::to_value(value) {
        Ok(Value::Object(fields)) => Ok(fields),
        Ok(_) => Err(CoreError::Internal("配置必须为 JSON 对象".to_string())),
        Err(err) => Err(CoreError::Internal(format!("序列化配置失败: {err}"))),
    }
}

fn raw_connections(state: &mut Map<String, Value>) -> Result<&mut Vec<Value>, CoreError> {
    let list = state
        .entry("connections")
        .or_insert_with(|| Value::Array(Vec::new()));
    if list.is_null() {
        *list = Value::Array(Vec::new());
    }
    list.as_array_mut()
        .ok_or_else(|| CoreError::Internal("配置中的 connections 必须为数组".to_string()))
}

fn connection_id(value: &Value) -> Option<&str> {
    value.get("id").and_then(Value::as_str)
}

fn parse_commands(state: &Map<String, Value>) -> Result<CommandState, CoreError> {
    match state.get("commands") {
        None => Ok(CommandState::default()),
        Some(value) => serde_json::from_value(value.clone())
            .map_err(|_| CoreError::Internal("读取命令配置失败".into())),
    }
}

fn parse_raw_connections(state: &Map<String, Value>) -> Result<Vec<Connection>, CoreError> {
    match state.get("connections") {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(value) => serde_json::from_value::<Vec<Connection>>(value.clone())
            .map_err(|err| CoreError::Internal(format!("读取连接配置失败: {err}"))),
    }
}

fn read_group_jump_hosts(state: &Map<String, Value>) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    if let Some(obj) = state.get("groupJumpHosts").and_then(Value::as_object) {
        for (group, jump_val) in obj {
            let g = group.trim();
            let j = jump_val.as_str().map(str::trim).unwrap_or_default();
            if !g.is_empty() && !j.is_empty() {
                map.insert(g.to_owned(), j.to_owned());
            }
        }
    }
    map
}

fn write_group_jump_hosts(state: &mut Map<String, Value>, map: &BTreeMap<String, String>) {
    let mut normalized = Map::new();
    for (group, jump_id) in map {
        let g = group.trim();
        let j = jump_id.trim();
        if !g.is_empty() && !j.is_empty() {
            normalized.insert(g.to_owned(), Value::String(j.to_owned()));
        }
    }
    if normalized.is_empty() {
        state.remove("groupJumpHosts");
    } else {
        state.insert("groupJumpHosts".to_string(), Value::Object(normalized));
    }
}

fn read_connection_groups(state: &Map<String, Value>) -> Vec<String> {
    let mut groups = Vec::new();
    if let Some(items) = state.get("connectionGroups").and_then(Value::as_array) {
        for item in items {
            if let Some(name) = item.as_str().map(str::trim).filter(|s| !s.is_empty())
                && !groups.iter().any(|existing| existing == name)
            {
                groups.push(name.to_owned());
            }
        }
    }
    groups
}

fn write_connection_groups(state: &mut Map<String, Value>, groups: &[String]) {
    let mut normalized = Vec::new();
    for group in groups {
        let trimmed = group.trim();
        if !trimmed.is_empty() && !normalized.iter().any(|existing| existing == trimmed) {
            normalized.push(trimmed.to_owned());
        }
    }
    if normalized.is_empty() {
        state.remove("connectionGroups");
    } else {
        state.insert(
            "connectionGroups".to_string(),
            Value::Array(normalized.into_iter().map(Value::String).collect()),
        );
    }
}

pub fn normalize_settings(mut settings: Settings) -> Settings {
    settings.ssh_reconnect = settings.ssh_reconnect.normalized();
    if !matches!(settings.theme.as_str(), "light" | "dark" | "system") {
        settings.theme = "dark".to_string();
    }
    settings.light_skin = settings.light_skin.trim().to_string();
    settings.dark_skin = settings.dark_skin.trim().to_string();
    if settings.language != "en" {
        settings.language = "zh".to_string();
    }
    if settings.keepalive <= 0 {
        settings.keepalive = 45;
    }
    if settings.max_transfers <= 0 {
        settings.max_transfers = 5;
    }
    if settings.terminal_font_size <= 0 {
        settings.terminal_font_size = 14;
    }
    settings.terminal_font_size = settings.terminal_font_size.clamp(10, 32);
    if settings.terminal_font_family.trim().is_empty() {
        settings.terminal_font_family = kun_proto::DEFAULT_TERMINAL_FONT_FAMILY.to_owned();
    }
    settings.keybindings = settings
        .keybindings
        .into_iter()
        .filter_map(|(id, chord)| {
            let id = id.trim();
            let chord = chord.trim();
            (!id.is_empty() && !chord.is_empty()).then(|| (id.to_owned(), chord.to_owned()))
        })
        .collect();
    settings
}

fn default_state() -> LegacyConfigState {
    LegacyConfigState {
        settings: normalize_settings(Settings::default()),
        ..LegacyConfigState::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kun_proto::CommandStep;

    #[test]
    fn retry_credentials_and_policy_are_resolved_from_the_same_saved_target() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("config.json"));
        let profile = store.save_connection(Connection {
            host: "old.invalid".into(), name: "App".into(), username: "test".into(),
            password: "test-only".into(), auto_reconnect: Some(true),
            ..Default::default()
        }).unwrap();
        assert_eq!(store.saved_ssh_route(&profile, true).unwrap().target.password, "test-only");
        store.update_port_forwards(|rules| rules.push(PortForwardRule {
            id: "tunnel".into(), connection_id: profile.id.clone(), auto_start: true,
            ..Default::default()
        })).unwrap();
        assert!(store.saved_ssh_route(&profile, true).unwrap().port_forwards[0].auto_start);
        store.update_port_forwards(|rules| rules.clear()).unwrap();
        assert!(
            store
                .saved_ssh_route(&profile, true)
                .unwrap()
                .port_forwards
                .is_empty()
        );
        let mut edited = profile.clone();
        edited.auto_reconnect = Some(false);
        store.save_connection(edited.clone()).unwrap();
        assert!(store.saved_ssh_route(&profile, true).is_err());
        assert!(store.saved_ssh_route(&profile, false).is_ok());
        edited.host = "new.invalid".into();
        edited.password = "changed".into();
        edited.auto_reconnect = Some(true);
        store.save_connection(edited).unwrap();
        for retry in [true, false] {
            assert!(store.saved_ssh_route(&profile, retry).is_err());
        }
    }

    fn switch_command(password: &str) -> CustomCommand {
        CustomCommand {
            id: "switch".into(),
            steps: vec![
                CommandStep {
                    id: "start".into(),
                    send: "su - root".into(),
                    ..Default::default()
                },
                CommandStep {
                    id: "password".into(),
                    wait_for: "Password:".into(),
                    send: password.into(),
                    secret: true,
                },
            ],
            ..Default::default()
        }
    }

    #[test]
    fn command_edits_redact_and_preserve_secrets_by_step_id() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("config.json"));
        let password = "enc:v1:literal-password ";
        let saved = store
            .update_commands(|state| state.commands.push(switch_command(password)))
            .unwrap();
        assert_eq!(saved.commands[0], switch_command(""));
        assert_eq!(store.load_readonly().state.commands, saved);
        let raw = fs::read_to_string(store.path()).unwrap();
        assert!(!raw.contains(password));
        let stored: LegacyConfigState = serde_json::from_str(&raw).unwrap();
        let ciphertext = &stored.commands.commands[0].steps[1].send;
        assert!(ciphertext.starts_with(ENCRYPTED_SECRET_PREFIX));
        assert_eq!(
            store.read_command_with_secrets("switch").unwrap(),
            switch_command(password)
        );

        let updated = store
            .update_commands(|state| {
                assert_eq!(*state, saved);
                let command = &mut state.commands[0];
                command.title = "Renamed".into();
                command.steps.insert(
                    0,
                    CommandStep {
                        id: "new".into(),
                        send: "whoami".into(),
                        ..Default::default()
                    },
                );
            })
            .unwrap();
        assert!(updated.commands[0].steps[2].send.is_empty());
        assert!(
            fs::read_to_string(store.path())
                .unwrap()
                .contains(ciphertext)
        );
        assert_eq!(
            store.read_command_with_secrets("switch").unwrap().steps[2].send,
            password
        );

        store
            .update_commands(|state| {
                state.commands[0].steps[2].send = "changed".into();
            })
            .unwrap();
        assert_eq!(
            store.read_command_with_secrets("switch").unwrap().steps[2].send,
            "changed"
        );
        assert!(
            !fs::read_to_string(store.path())
                .unwrap()
                .contains("changed")
        );
        store
            .update_commands(|state| {
                state.commands[0].steps[2].secret = false;
            })
            .unwrap();
        assert!(
            store.read_command_with_secrets("switch").unwrap().steps[2]
                .send
                .is_empty()
        );
        assert!(
            !fs::read_to_string(store.path())
                .unwrap()
                .contains(ENCRYPTED_SECRET_PREFIX)
        );
    }

    #[test]
    fn command_aliases_round_trip_and_reject_invalid_or_duplicate_entries() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("config.json"));
        let saved = store
            .update_commands(|state| {
                state.aliases.push(kun_proto::CommandAlias {
                    id: "a1".into(),
                    name: "  ll  ".into(),
                    expansion: "  ls -l  ".into(),
                    description: " 详细列表 ".into(),
                    shells: vec!["posix".into()],
                    enabled: true,
                });
                state.aliases.push(kun_proto::CommandAlias {
                    id: "a2".into(),
                    name: "ll".into(),
                    expansion: "Get-ChildItem".into(),
                    description: String::new(),
                    shells: vec!["powershell".into()],
                    enabled: true,
                });
            })
            .unwrap();
        assert_eq!(saved.aliases[0].name, "ll");
        assert_eq!(saved.aliases[0].expansion, "ls -l");
        assert_eq!(saved.aliases[0].description, "详细列表");
        assert_eq!(store.load_readonly().state.commands.aliases, saved.aliases);

        let before = fs::read_to_string(store.path()).unwrap();
        let duplicate = save_alias(&store, "ll", "ls -la", "posix");
        assert!(duplicate.is_err());
        let invalid = save_alias(&store, "1 bad", "ls", "posix");
        assert!(invalid.is_err());
        let empty = save_alias(&store, "x", "", "posix");
        assert!(empty.is_err());
        assert_eq!(fs::read_to_string(store.path()).unwrap(), before);

        // Only enabled entries reserve a name; disabled duplicates are allowed.
        let disabled = save_alias_with(&store, "ll", "ls -la", "posix", false);
        assert!(disabled.is_ok());
    }

    fn save_alias(
        store: &ConfigStore,
        name: &str,
        expansion: &str,
        shell: &str,
    ) -> Result<CommandState, CoreError> {
        save_alias_with(store, name, expansion, shell, true)
    }

    fn save_alias_with(
        store: &ConfigStore,
        name: &str,
        expansion: &str,
        shell: &str,
        enabled: bool,
    ) -> Result<CommandState, CoreError> {
        store.update_commands(|state| {
            state.aliases.push(kun_proto::CommandAlias {
                id: format!("test-{name}-{shell}-{enabled}"),
                name: name.into(),
                expansion: expansion.into(),
                description: String::new(),
                shells: vec![shell.into()],
                enabled,
            });
        })
    }

    #[test]
    fn command_secrets_fail_closed_on_unrelated_ids_and_invalid_ciphertext() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("config.json"));
        store
            .update_commands(|state| state.commands.push(switch_command("test-secret")))
            .unwrap();
        assert!(
            store
                .update_commands(|state| state.commands[0].id = "other".into())
                .is_err()
        );
        assert!(
            store
                .update_commands(|state| state.commands[0].steps[1].id = "other".into())
                .is_err()
        );
        assert!(
            store
                .update_commands(|state| state.commands[0].steps[1].id = "start".into())
                .is_err()
        );
        assert!(store.read_command_with_secrets("other").is_err());
        assert_eq!(
            store.read_command_with_secrets("switch").unwrap(),
            switch_command("test-secret")
        );
        let mut raw = store.read_raw_state_or_default().unwrap();
        for malformed in ["enc:v1:broken", "plaintext"] {
            raw["commands"]["commands"][0]["steps"][1]["send"] = malformed.into();
            store.write_raw_state(&raw).unwrap();
            let err = store.read_command_with_secrets("switch").unwrap_err();
            assert!(!err.to_string().contains(malformed));
            assert!(
                store.load_readonly().state.commands.commands[0].steps[1]
                    .send
                    .is_empty()
            );
        }
    }

    #[test]
    fn login_command_checks_profile_and_clears_binding_on_disable_or_deletion() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("config.json"));
        store
            .update_commands(|state| {
                state.commands.push(switch_command("test-secret"));
                state.commands.push(CustomCommand {
                    id: "pwd".into(),
                    command: "pwd".into(),
                    ..Default::default()
                });
            })
            .unwrap();
        let mut conn = store
            .save_connection(Connection {
                name: "Example".into(),
                host: "example.test".into(),
                username: "tester".into(),
                login_command_id: "switch".into(),
                ..Default::default()
            })
            .unwrap();
        let read = |c: &Connection| store.read_login_command_with_secrets(c).unwrap();
        assert_eq!(read(&conn), Some(switch_command("test-secret")));
        for stale in [
            Connection {
                id: String::new(),
                ..conn.clone()
            },
            Connection {
                host: "other.test".into(),
                ..conn.clone()
            },
            Connection {
                port: 2222,
                ..conn.clone()
            },
            Connection {
                username: "other".into(),
                ..conn.clone()
            },
            Connection {
                login_command_id: "pwd".into(),
                ..conn.clone()
            },
            Connection {
                protocol: "ftp".into(),
                ..conn.clone()
            },
        ] {
            assert!(read(&stale).is_none());
        }
        let old = conn.clone();
        conn.login_command_id.clear();
        store.save_connection(conn.clone()).unwrap();
        assert!(read(&old).is_none());
        conn.login_command_id = "pwd".into();
        store.save_connection(conn.clone()).unwrap();
        assert_eq!(read(&conn).unwrap().command, "pwd");
        store
            .update_commands(|state| state.commands.retain(|command| command.id == "pwd"))
            .unwrap();
        assert_eq!(read(&conn).unwrap().command, "pwd");
        store
            .update_commands(|state| state.commands.clear())
            .unwrap();
        assert!(read(&conn).is_none());
        assert!(
            store.load_readonly().state.connections[0]
                .login_command_id
                .is_empty()
        );
        assert!(store.save_connection(conn.clone()).is_err());
        conn.protocol = "ftp".into();
        assert!(
            store
                .save_connection(conn)
                .unwrap()
                .login_command_id
                .is_empty()
        );
    }

    #[test]
    fn reads_legacy_config_readonly_and_redacts_secrets() {
        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join("config.json");
        let encrypted_pw = encrypt_secret(dir.path(), "my-ssh-pass").unwrap();
        let encrypted_key = encrypt_secret(dir.path(), "sk-live-test").unwrap();

        let legacy_json = serde_json::json!({
            "connections": [{
                "id": "c-prod",
                "name": "Prod API",
                "host": "192.168.1.50",
                "port": 22,
                "username": "deploy",
                "password": encrypted_pw,
                "authType": "password",
                "protocol": "ssh",
                "osType": "linux",
                "group": "生产环境",
                "status": "disconnected"
            }],
            "settings": {
                "theme": "light",
                "terminalFontSize": 16,
                "ai": {
                    "mode": "openai",
                    "openAIBaseURL": "https://api.openai.com",
                    "openAIAPIKey": encrypted_key,
                    "openAIModel": "gpt-4o"
                }
            }
        });
        let raw_text = serde_json::to_string_pretty(&legacy_json).unwrap();
        fs::write(&config_path, &raw_text).unwrap();

        let store = ConfigStore::at(&config_path);
        let result = store.load_readonly();
        assert!(result.loaded_from_disk);
        assert!(result.warning.is_none());
        assert_eq!(result.state.settings.theme, "light");
        assert_eq!(result.state.settings.terminal_font_size, 16);
        assert!(result.state.settings.ai.openai_api_key.is_empty());
        assert_eq!(result.state.connections.len(), 1);
        assert!(result.state.connections[0].password.is_empty());

        let unsealed = store.read_connection_with_secrets("c-prod").unwrap();
        assert_eq!(unsealed.password, "my-ssh-pass");

        assert_eq!(fs::read_to_string(&config_path).unwrap(), raw_text);
    }

    #[test]
    fn switching_to_local_preserves_the_saved_openai_key() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("config.json"));
        let openai = AIProviderSettings {
            mode: "openai".into(),
            openai_api_key: "example-key".into(),
            openai_model: "test-model".into(),
            ..Default::default()
        };
        let mut provider = store.save_ai_provider(openai).unwrap();
        assert!(provider.openai_api_key.is_empty());
        provider.mode = "local".into();
        provider.local_command = "claude".into();
        store.save_ai_provider(provider).unwrap();
        let mut provider = store.load_ai_provider().unwrap();
        assert!(provider.openai_api_key.is_empty());
        assert_eq!(provider.local_command, "claude");
        provider.mode = "openai".into();
        store.save_ai_provider(provider).unwrap();
        assert_eq!(store.load_ai_provider().unwrap().openai_api_key, "example-key");
    }

    #[test]
    fn preserves_multi_provider_secrets_and_clears_optional_fields() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("config.json"));
        let settings = AIProviderSettings {
            mode: "openai".into(),
            local_command: "codex".into(),
            local_model: "gpt-5.4".into(),
            reasoning_effort: "high".into(),
            active_provider_id: "p-ds".into(),
            providers: vec![AiApiProvider {
                id: "p-ds".into(),
                name: "DeepSeek".into(),
                kind: "deepseek".into(),
                base_url: "https://api.deepseek.com".into(),
                api_key: "sk-ds-secret".into(),
                models: vec!["deepseek-chat".into()],
                multi_modal: false,
            }],
            ..Default::default()
        };
        let saved = store.save_ai_provider(settings).unwrap();
        assert!(saved.providers[0].api_key.is_empty());
        assert!(store.load_readonly().state.settings.ai.providers[0]
            .api_key
            .is_empty());

        let disk_raw = fs::read_to_string(store.path()).unwrap();
        assert!(disk_raw.contains(ENCRYPTED_SECRET_PREFIX));
        assert!(!disk_raw.contains("sk-ds-secret"));

        // Switching to local and clearing optional fields preserves the provider secret while
        // removing cleared optional fields from disk.
        let mut next = saved;
        next.mode = "local".into();
        next.local_model.clear();
        next.reasoning_effort.clear();
        let saved = store.save_ai_provider(next).unwrap();
        assert!(saved.local_model.is_empty());
        assert!(saved.reasoning_effort.is_empty());
        assert_eq!(
            store
                .load_api_provider_by_id("p-ds")
                .unwrap()
                .unwrap()
                .api_key,
            "sk-ds-secret"
        );
        let on_disk: Value = serde_json::from_slice(&fs::read(store.path()).unwrap()).unwrap();
        assert!(on_disk["settings"]["ai"].get("localModel").is_none());
        assert!(on_disk["settings"]["ai"].get("reasoningEffort").is_none());

        // Returning to openai mode decrypts provider key again, and migrates default-openai.
        let mut back = saved;
        back.mode = "openai".into();
        back.openai_api_key = "sk-legacy-key".into();
        back.providers.push(AiApiProvider {
            id: "default-openai".into(),
            name: "OpenAI".into(),
            kind: "openai".into(),
            base_url: "https://api.openai.com".into(),
            api_key: String::new(),
            models: vec!["gpt-4o".into()],
            multi_modal: true,
        });
        store.save_ai_provider(back).unwrap();
        let loaded = store.load_ai_provider().unwrap();
        assert_eq!(loaded.providers[0].api_key, "sk-ds-secret");
        assert_eq!(loaded.providers[1].api_key, "sk-legacy-key");
    }

    #[test]
    fn missing_config_returns_clean_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("missing.json"));
        let res = store.load_readonly();
        assert!(!res.loaded_from_disk);
        assert_eq!(res.state.settings.theme, "dark");
        assert_eq!(res.state.settings.terminal_font_size, 14);
        assert!(res.state.settings.enable_animate);
    }

    #[test]
    fn interface_animations_default_to_on_and_remember_opt_out() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("config.json"));
        fs::write(store.path(), r#"{"settings":{"theme":"light"}}"#).unwrap();
        let mut settings = store.load_readonly().state.settings;
        assert!(settings.enable_animate);

        settings.enable_animate = false;
        store.save_preferences(&settings, &["enableAnimate"]).unwrap();
        assert!(!store.load_readonly().state.settings.enable_animate);
    }

    #[test]
    fn saves_theme_without_changing_other_config_values() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("config.json"));
        let mut expected = serde_json::json!({
            "connections": [{"id": "legacy", "password": "enc:v1:example"}],
            "settings": {
                "theme": "dark",
                "terminalFontSize": 18,
                "ai": {"openAIAPIKey": "enc:v1:example"},
                "legacyExtension": {"enabled": true}
            },
            "legacyExtension": {"version": 1}
        });
        fs::write(store.path(), serde_json::to_vec(&expected).unwrap()).unwrap();

        store.save_theme("light").unwrap();
        expected["settings"]["theme"] = "light".into();
        let on_disk: Value = serde_json::from_slice(&fs::read(store.path()).unwrap()).unwrap();
        assert_eq!(on_disk, expected);
        assert_eq!(store.load_readonly().state.settings.theme, "light");
    }

    #[test]
    fn saves_theme_for_missing_config_and_preserves_invalid_config() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("config.json"));
        assert!(store.save_theme("invalid").is_err());
        assert!(!store.path().exists());
        store.save_theme("system").unwrap();
        assert_eq!(store.load_readonly().state.settings.theme, "system");
        store.save_theme("light").unwrap();
        assert_eq!(store.load_readonly().state.settings.theme, "light");

        let invalid = r#"{"settings":{"terminalFontSize":"large"}}"#;
        fs::write(store.path(), invalid).unwrap();
        assert!(store.save_theme("dark").is_err());
        assert_eq!(fs::read_to_string(store.path()).unwrap(), invalid);
    }

    #[test]
    fn saves_appearance_and_skins_preserving_unrelated_fields() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("config.json"));
        let seed = serde_json::json!({
            "connections": [{"id": "c1"}],
            "settings": {
                "theme": "dark",
                "terminalFontSize": 18,
                "legacyExtension": {"enabled": true}
            },
            "legacyExtension": {"version": 2}
        });
        fs::write(store.path(), serde_json::to_vec(&seed).unwrap()).unwrap();

        store
            .save_appearance("system", "github-light", "tokyo-night")
            .unwrap();
        let loaded = store.load_readonly();
        assert_eq!(loaded.state.settings.theme, "system");
        assert_eq!(loaded.state.settings.light_skin, "github-light");
        assert_eq!(loaded.state.settings.dark_skin, "tokyo-night");
        assert_eq!(loaded.state.settings.terminal_font_size, 18);
        assert_eq!(loaded.state.connections.len(), 1);
        let raw: Value = serde_json::from_slice(&fs::read(store.path()).unwrap()).unwrap();
        assert_eq!(raw["legacyExtension"]["version"], 2);
        assert_eq!(raw["settings"]["legacyExtension"]["enabled"], true);
    }

    #[test]
    fn saves_background_session_service_preserving_unrelated_fields() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("config.json"));
        let seed = serde_json::json!({
            "connections": [{"id": "c1"}],
            "settings": {
                "theme": "light",
                "terminalFontSize": 17,
                "legacyExtension": {"enabled": true}
            },
            "legacyExtension": {"version": 3}
        });
        fs::write(store.path(), serde_json::to_vec(&seed).unwrap()).unwrap();

        let saved_on = store
            .save_preferences(
                &Settings {
                    background_session_service: true,
                    ..Settings::default()
                },
                &["backgroundSessionService"],
            )
            .unwrap();
        assert!(saved_on.background_session_service);
        assert_eq!(saved_on.theme, "light");
        assert_eq!(saved_on.terminal_font_size, 17);

        let saved_off = store
            .save_preferences(
                &Settings {
                    background_session_service: false,
                    ..Settings::default()
                },
                &["backgroundSessionService"],
            )
            .unwrap();
        assert!(!saved_off.background_session_service);
        assert_eq!(saved_off.theme, "light");
        assert_eq!(saved_off.terminal_font_size, 17);

        let raw: Value = serde_json::from_slice(&fs::read(store.path()).unwrap()).unwrap();
        assert_eq!(raw["settings"]["backgroundSessionService"], false);
        assert_eq!(raw["legacyExtension"]["version"], 3);
        assert_eq!(raw["settings"]["legacyExtension"]["enabled"], true);
    }

    #[test]
    fn saves_edits_and_deletes_connections_while_preserving_ai_data() {
        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join("config.json");
        let seed = serde_json::json!({
            "connections": [],
            "settings": {"theme": "light", "legacyExtension": {"enabled": true}},
            "aiTasks": [{"id": "t1", "goal": "keep-me"}],
            "aiKnowledgeDocuments": [{"id": "k1", "title": "doc"}],
            "legacyExtension": {"version": 1}
        });
        fs::write(&config_path, serde_json::to_string(&seed).unwrap()).unwrap();

        let store = ConfigStore::at(&config_path);
        let saved = store
            .save_connection(Connection {
                name: "Prod".to_string(),
                host: "10.0.0.5".to_string(),
                port: 2222,
                username: "ops".to_string(),
                password: "pw-1".to_string(),
                auth_type: "password".to_string(),
                group: "生产环境".to_string(),
                ..Default::default()
            })
            .unwrap();
        assert!(!saved.id.is_empty());
        assert!(saved.password.is_empty());

        // Check encrypted on disk and decrypted on demand.
        let disk_raw = fs::read_to_string(&config_path).unwrap();
        assert!(disk_raw.contains(ENCRYPTED_SECRET_PREFIX));
        assert!(disk_raw.contains("keep-me"));
        assert_eq!(
            store
                .read_connection_with_secrets(&saved.id)
                .unwrap()
                .password,
            "pw-1"
        );

        let mut on_disk: Value = serde_json::from_str(&disk_raw).unwrap();
        on_disk["connections"][0]["futureField"] = serde_json::json!(["keep"]);
        fs::write(&config_path, serde_json::to_vec(&on_disk).unwrap()).unwrap();

        // Editing and touching a connection preserve existing secrets and opaque fields.
        let mut edited = saved.clone();
        edited.name = "Prod Renamed".to_string();
        store.save_connection(edited).unwrap();
        assert_eq!(
            store
                .read_connection_with_secrets(&saved.id)
                .unwrap()
                .password,
            "pw-1"
        );
        store
            .touch_connection(&saved.id, "2026-12-11 15:55")
            .unwrap();
        let after_edit: Value = serde_json::from_slice(&fs::read(&config_path).unwrap()).unwrap();
        assert_eq!(
            after_edit["connections"][0]["futureField"],
            serde_json::json!(["keep"])
        );
        assert_eq!(
            after_edit["connections"][0]["lastConnected"],
            "2026-12-11 15:55"
        );

        store.delete_connection(&saved.id).unwrap();
        assert!(store.load_readonly().state.connections.is_empty());
        let after_delete: Value = serde_json::from_slice(&fs::read(&config_path).unwrap()).unwrap();
        assert_eq!(after_delete, seed);
    }

    #[test]
    fn saves_edits_and_deletes_port_forward_rules_preserving_other_config_fields() {
        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join("config.json");
        let seed = serde_json::json!({
            "connections": [{"id": "c1", "name": "Prod", "host": "10.0.0.8", "port": 22, "username": "root"}],
            "settings": {"theme": "dark"},
            "legacyExtension": {"version": 7}
        });
        fs::write(&config_path, serde_json::to_vec(&seed).unwrap()).unwrap();

        let store = ConfigStore::at(&config_path);
        let rules = store
            .update_port_forwards(|list| {
                list.push(PortForwardRule {
                    id: "pf-1".into(),
                    scope: PortForwardScope::Private,
                    connection_id: "c1".into(),
                    group: "ignored".into(),
                    name: " MySQL ".into(),
                    direction: PortForwardDirection::Local,
                    kind: Default::default(),
                    local_host: String::new(),
                    local_port: 3307,
                    remote_host: " 127.0.0.1 ".into(),
                    remote_port: 3306,
                    auto_start: true,
                    open_browser: false,
                });
                list.push(PortForwardRule {
                    id: "pf-2".into(),
                    scope: PortForwardScope::Private,
                    connection_id: "c1".into(),
                    group: String::new(),
                    name: " Webhook ".into(),
                    direction: PortForwardDirection::Remote,
                    kind: Default::default(),
                    local_host: "127.0.0.1".into(),
                    local_port: 9000,
                    remote_host: String::new(),
                    remote_port: 19000,
                    auto_start: false,
                    open_browser: true,
                });
                list.push(PortForwardRule {
                    id: "pf-shared".into(),
                    scope: PortForwardScope::Shared,
                    connection_id: "c1".into(),
                    group: " 生产环境 ".into(),
                    name: " Redis ".into(),
                    direction: PortForwardDirection::Local,
                    kind: Default::default(),
                    local_host: "127.0.0.1".into(),
                    local_port: 6379,
                    remote_host: "127.0.0.1".into(),
                    remote_port: 6379,
                    auto_start: true,
                    open_browser: false,
                });
            })
            .unwrap();
        assert_eq!(rules.len(), 3);
        assert_eq!(rules[0].name, "MySQL");
        assert!(rules[0].group.is_empty());
        assert_eq!(rules[0].direction, PortForwardDirection::Local);
        assert_eq!(rules[0].local_host, "127.0.0.1");
        assert_eq!(rules[1].name, "Webhook");
        assert_eq!(rules[1].direction, PortForwardDirection::Remote);
        assert_eq!(rules[1].remote_host, "127.0.0.1");
        assert!(!rules[1].open_browser);
        assert_eq!(rules[2].scope, PortForwardScope::Shared);
        assert!(rules[2].connection_id.is_empty());
        assert_eq!(rules[2].group, "生产环境");

        let loaded = store.load_readonly();
        assert_eq!(loaded.state.port_forwards, rules);

        // Deleting c1 removes private rules for c1 while preserving shared group rules.
        store.delete_connection("c1").unwrap();
        let remaining = store.load_readonly().state.port_forwards;
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].id, "pf-shared");

        store.update_port_forwards(|list| list.clear()).unwrap();
        assert!(store.load_readonly().state.port_forwards.is_empty());

        let raw: Value = serde_json::from_slice(&fs::read(&config_path).unwrap()).unwrap();
        assert!(raw.get("portForwards").is_none());
        assert_eq!(raw["legacyExtension"]["version"], 7);
    }

    #[test]
    fn adds_renames_and_deletes_connection_groups_preserving_secrets_and_updating_shared_forwards() {
        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join("config.json");
        let store = ConfigStore::at(&config_path);

        let groups = store.add_connection_group(" Staging ").unwrap();
        assert_eq!(groups, vec!["Staging".to_string()]);
        assert_eq!(
            store.load_readonly().state.connection_groups,
            vec!["Staging".to_string()]
        );
        assert!(store.add_connection_group("   ").is_err());

        let saved_conn = store
            .save_connection(Connection {
                name: "API".into(),
                host: "10.0.0.10".into(),
                port: 22,
                username: "ops".into(),
                password: "secret-pw".into(),
                auth_type: "password".into(),
                group: "Staging".into(),
                ..Default::default()
            })
            .unwrap();
        let other_conn = store
            .save_connection(Connection {
                name: "DB".into(),
                host: "10.0.0.11".into(),
                port: 22,
                username: "ops".into(),
                password: "db-pw".into(),
                auth_type: "password".into(),
                group: "Prod".into(),
                ..Default::default()
            })
            .unwrap();

        store
            .update_port_forwards(|list| {
                list.push(PortForwardRule {
                    id: "pf-shared-stage".into(),
                    scope: PortForwardScope::Shared,
                    group: "Staging".into(),
                    name: "App".into(),
                    local_port: 3000,
                    remote_port: 3000,
                    ..Default::default()
                });
                list.push(PortForwardRule {
                    id: "pf-private-stage".into(),
                    scope: PortForwardScope::Private,
                    connection_id: saved_conn.id.clone(),
                    name: "Private".into(),
                    local_port: 4000,
                    remote_port: 4000,
                    ..Default::default()
                });
                list.push(PortForwardRule {
                    id: "pf-shared-prod".into(),
                    scope: PortForwardScope::Shared,
                    group: "Prod".into(),
                    name: "Prod Redis".into(),
                    local_port: 6379,
                    remote_port: 6379,
                    ..Default::default()
                });
            })
            .unwrap();

        let renamed = store.rename_connection_group("Staging", "QA").unwrap();
        assert_eq!(renamed.groups, vec!["QA".to_string()]);
        assert_eq!(
            renamed
                .connections
                .iter()
                .find(|c| c.id == saved_conn.id)
                .unwrap()
                .group,
            "QA"
        );
        assert_eq!(
            renamed
                .port_forwards
                .iter()
                .find(|r| r.id == "pf-shared-stage")
                .unwrap()
                .group,
            "QA"
        );
        assert_eq!(
            renamed
                .port_forwards
                .iter()
                .find(|r| r.id == "pf-private-stage")
                .unwrap()
                .connection_id,
            saved_conn.id
        );
        assert_eq!(
            store
                .read_connection_with_secrets(&saved_conn.id)
                .unwrap()
                .password,
            "secret-pw"
        );

        let deleted = store.delete_connection_group("QA").unwrap();
        assert!(deleted.groups.is_empty());
        assert_eq!(
            deleted
                .connections
                .iter()
                .find(|c| c.id == saved_conn.id)
                .unwrap()
                .group,
            ""
        );
        assert_eq!(
            deleted
                .connections
                .iter()
                .find(|c| c.id == other_conn.id)
                .unwrap()
                .group,
            "Prod"
        );
        let remaining_ids: Vec<&str> = deleted
            .port_forwards
            .iter()
            .map(|r| r.id.as_str())
            .collect();
        assert_eq!(remaining_ids, vec!["pf-private-stage", "pf-shared-prod"]);
        assert_eq!(
            store
                .read_connection_with_secrets(&saved_conn.id)
                .unwrap()
                .password,
            "secret-pw"
        );
    }

    #[test]
    fn profile_marks_roundtrip_without_rewriting_saved_fields_or_creating_missing_profiles() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("config.json"));
        let mut raw = serde_json::json!({"connections":[{
            "id":"server", "name":"Web", "host":"host.test", "username":"operator",
            "password":"enc:v1:saved", "autoReconnect":true, "vendor":{"key":"value"}
        }]});
        std::fs::write(store.path(), raw.to_string()).unwrap();
        assert_eq!(
            store.load_readonly().state.connections[0].marks,
            Default::default()
        );
        store
            .update_connection_marks("server", |m| m.favorite = true)
            .unwrap();
        let marks = store
            .update_connection_marks("server", |m| {
                m.pinned = true;
                m.production = true;
            })
            .unwrap();
        assert!(marks.favorite && marks.pinned && marks.production);
        let mut saved = store.load_readonly().state.connections.remove(0);
        assert_eq!(saved.marks, marks);
        assert!(saved.password.is_empty());
        for key in ["favorite", "pinned", "production"] {
            raw["connections"][0][key] = true.into();
        }
        assert_eq!(
            Value::Object(store.read_raw_state_or_default().unwrap()),
            raw
        );
        assert!(store.update_connection_marks("missing", |_| {}).is_err());
        saved.marks = Default::default();
        store.save_connection(saved).unwrap();
        let state = store.load_readonly().state;
        assert_eq!(state.connections.len(), 1);
        assert_eq!(state.connections[0].marks, Default::default());
        let fields = &store.read_raw_state_or_default().unwrap()["connections"][0];
        assert_eq!(fields["vendor"]["key"], "value");
        assert_eq!(fields["password"], "enc:v1:saved");
        assert_eq!(fields["autoReconnect"], true);
    }

    #[test]
    fn moves_connection_between_groups_preserving_secrets_and_opaque_fields() {
        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join("config.json");
        let store = ConfigStore::at(&config_path);

        store.add_connection_group("Prod").unwrap();
        let saved = store
            .save_connection(Connection {
                name: "Gateway".into(),
                host: "10.0.0.20".into(),
                port: 22,
                username: "ops".into(),
                password: "gateway-secret".into(),
                auth_type: "password".into(),
                group: "Staging".into(),
                ..Default::default()
            })
            .unwrap();

        let mut raw: Value = serde_json::from_slice(&fs::read(&config_path).unwrap()).unwrap();
        raw["connections"][0]
            .as_object_mut()
            .unwrap()
            .insert("customTag".into(), Value::String("keep-me".into()));
        fs::write(&config_path, serde_json::to_vec_pretty(&raw).unwrap()).unwrap();

        let moved_to_prod = store.move_connection_to_group(&saved.id, " Prod ").unwrap();
        assert_eq!(moved_to_prod.group, "Prod");
        assert!(moved_to_prod.password.is_empty());
        assert_eq!(
            store
                .read_connection_with_secrets(&saved.id)
                .unwrap()
                .password,
            "gateway-secret"
        );

        let moved_to_default = store.move_connection_to_group(&saved.id, "   ").unwrap();
        assert_eq!(moved_to_default.group, "");
        assert_eq!(
            store
                .read_connection_with_secrets(&saved.id)
                .unwrap()
                .password,
            "gateway-secret"
        );

        let raw_after: Value = serde_json::from_slice(&fs::read(&config_path).unwrap()).unwrap();
        assert_eq!(raw_after["connections"][0]["customTag"], "keep-me");
        assert_eq!(raw_after["connectionGroups"], serde_json::json!(["Prod"]));
        assert!(store.move_connection_to_group("missing-id", "Prod").is_err());
    }

    #[test]
    fn manages_group_jump_hosts_cycle_validation_cleanup_and_route_decryption() {
        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join("config.json");
        let store = ConfigStore::at(&config_path);

        let bastion_pub = store
            .save_connection(Connection {
                name: "Pub Bastion".into(),
                host: "47.10.0.1".into(),
                port: 2222,
                username: "jump".into(),
                password: "pub-secret-pw".into(),
                auth_type: "password".into(),
                group: "Bastions".into(),
                ..Default::default()
            })
            .unwrap();

        let bastion_inner = store
            .save_connection(Connection {
                name: "Inner Bastion".into(),
                host: "10.0.0.2".into(),
                port: 22,
                username: "relay".into(),
                auth_type: "key".into(),
                private_key_path: "~/.ssh/id_relay".into(),
                passphrase: "inner-key-pass".into(),
                group: "Bastions".into(),
                jump_mode: JumpHostMode::Custom,
                jump_host_id: bastion_pub.id.clone(),
                ..Default::default()
            })
            .unwrap();

        let mut target = store
            .save_connection(Connection {
                name: "Core DB".into(),
                host: "10.0.2.18".into(),
                port: 22,
                username: "dba".into(),
                password: "db-secret-pw".into(),
                auth_type: "password".into(),
                group: "Prod".into(),
                ..Default::default()
            })
            .unwrap();

        // Bind group default jump host for Prod
        let jumps = store
            .set_group_jump_host("Prod", Some(&bastion_pub.id))
            .unwrap();
        assert_eq!(jumps.get("Prod").map(String::as_str), Some(bastion_pub.id.as_str()));

        // Resolve inherited route -> 1 hop with decrypted bastion password
        let (resolved_t, resolved_hops) = store.resolve_ssh_route_with_secrets(target.clone()).unwrap();
        assert_eq!(resolved_t.password, "db-secret-pw");
        assert_eq!(resolved_hops.len(), 1);
        assert_eq!(resolved_hops[0].id, bastion_pub.id);
        assert_eq!(resolved_hops[0].password, "pub-secret-pw");

        // Switch target to Custom -> bastion_inner (2 hops) and resolve decrypted secrets
        target.jump_mode = JumpHostMode::Custom;
        target.jump_host_id = bastion_inner.id.clone();
        let saved_custom = store.save_connection(target.clone()).unwrap();
        assert_eq!(saved_custom.jump_mode, JumpHostMode::Custom);
        let (_, hops2) = store.resolve_ssh_route_with_secrets(saved_custom.clone()).unwrap();
        assert_eq!(hops2.len(), 2);
        assert_eq!(hops2[0].id, bastion_pub.id);
        assert_eq!(hops2[0].password, "pub-secret-pw");
        assert_eq!(hops2[1].id, bastion_inner.id);
        assert_eq!(hops2[1].passphrase, "inner-key-pass");

        // Cycle prevention on save_connection and set_group_jump_host
        let mut pub_edit = bastion_pub.clone();
        pub_edit.jump_mode = JumpHostMode::Custom;
        pub_edit.jump_host_id = bastion_inner.id.clone();
        assert!(store.save_connection(pub_edit).is_err());
        assert!(
            store
                .set_group_jump_host("Bastions", Some(&bastion_inner.id))
                .is_err()
        );

        // Switching back to Inherit clears stale jumpMode/jumpHostId keys on disk
        let mut reset_inherit = saved_custom.clone();
        reset_inherit.jump_mode = JumpHostMode::Inherit;
        store.save_connection(reset_inherit.clone()).unwrap();
        let disk: Value = serde_json::from_slice(&fs::read(&config_path).unwrap()).unwrap();
        let db_json = disk["connections"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["id"] == saved_custom.id)
            .unwrap();
        assert!(db_json.get("jumpMode").is_none());
        assert!(db_json.get("jumpHostId").is_none());

        // Rename group migrates groupJumpHosts
        let renamed = store.rename_connection_group("Prod", "Production").unwrap();
        assert_eq!(
            renamed.group_jump_hosts.get("Production").map(String::as_str),
            Some(bastion_pub.id.as_str())
        );
        assert!(!renamed.group_jump_hosts.contains_key("Prod"));

        // Deleting bastion_pub resets custom children (bastion_inner -> Direct) & clears groupJumpHosts
        let after_del = store.delete_connection(&bastion_pub.id).unwrap();
        assert!(!after_del.group_jump_hosts.contains_key("Production"));
        let inner_after = after_del
            .connections
            .iter()
            .find(|c| c.id == bastion_inner.id)
            .unwrap();
        assert_eq!(inner_after.jump_mode, JumpHostMode::Direct);
        assert!(inner_after.jump_host_id.is_empty());

        // Deleting a group clears its default jump host if bound
        store
            .set_group_jump_host("Production", Some(&bastion_inner.id))
            .unwrap();
        let after_grp_del = store.delete_connection_group("Production").unwrap();
        assert!(!after_grp_del.group_jump_hosts.contains_key("Production"));
    }
}
