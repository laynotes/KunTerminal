mod images;
mod tools;

use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{LazyLock, Mutex as StdMutex};

use kun_proto::AIProviderSettings;
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{ChildStderr, Command};
use tokio::sync::Mutex;
use tokio::task::JoinHandle;

use super::{ChatRequest, RESPONSE_LIMIT, StreamEvent, ai_error, messages, redact};
use crate::CoreError;

const STDERR_LIMIT: usize = 16 * 1024;
pub const LOCAL_CLI_PRESETS: &[(&str, &str)] = &[
    ("Codex", "codex"),
    ("Claude", "claude"),
    ("Antigravity", "agy"),
    ("Gemini", "gemini"),
    ("Ollama", "ollama run qwen2.5-coder:7b"),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalCliModel {
    pub id: String,
    pub label: String,
    pub effort_levels: Option<Vec<String>>,
}

#[derive(Clone, Debug)]
pub struct LocalCliOption {
    pub label: &'static str,
    pub command: &'static str,
    pub path: Option<PathBuf>,
    pub default_model: Option<String>,
    pub default_effort: Option<String>,
    pub models: Vec<LocalCliModel>,
    pub effort_levels: Vec<String>,
    pub supports_effort: bool,
}

struct LocalCli {
    executable: PathBuf,
    arguments: Vec<String>,
    path: OsString,
}

pub fn start_cli_discovery() -> Result<JoinHandle<Vec<LocalCliOption>>, CoreError> {
    Ok(crate::ssh::ssh_runtime()?
        .spawn(async { discover_with_models(&local_cli_path(true).await).await }))
}

pub fn start_fast_cli_discovery() -> Result<JoinHandle<Vec<LocalCliOption>>, CoreError> {
    Ok(crate::ssh::ssh_runtime()?.spawn(async { discover_fast(&local_cli_path(true).await) }))
}

pub fn start_cli_model_enrichment(
    options: Vec<LocalCliOption>,
) -> Result<JoinHandle<Vec<LocalCliOption>>, CoreError> {
    Ok(crate::ssh::ssh_runtime()?.spawn(enrich_subprocess_models(options)))
}

pub fn start_cli_detection(
    command: String,
) -> Result<JoinHandle<Result<PathBuf, CoreError>>, CoreError> {
    Ok(crate::ssh::ssh_runtime()?
        .spawn(async move { Ok(resolve_cli(&command, true).await?.executable) }))
}

const EFFORT_ORDER: &[&str] = &["low", "medium", "high", "xhigh", "max"];

static AGY_MODEL_EFFORTS: LazyLock<StdMutex<HashMap<String, Vec<String>>>> =
    LazyLock::new(|| StdMutex::new(HashMap::new()));

fn canonical_effort_list(efforts: &HashSet<&'static str>) -> Vec<String> {
    EFFORT_ORDER
        .iter()
        .copied()
        .filter(|level| efforts.contains(level))
        .map(str::to_owned)
        .collect()
}

fn cli_model(id: impl Into<String>, label: impl Into<String>) -> LocalCliModel {
    LocalCliModel {
        id: id.into(),
        label: label.into(),
        effort_levels: None,
    }
}

fn cli_model_with_efforts(
    id: impl Into<String>,
    label: impl Into<String>,
    effort_levels: Option<Vec<String>>,
) -> LocalCliModel {
    LocalCliModel {
        id: id.into(),
        label: label.into(),
        effort_levels,
    }
}

fn push_unique_cli_model(
    models: &mut Vec<LocalCliModel>,
    id: impl AsRef<str>,
    label: impl AsRef<str>,
) {
    push_unique_cli_model_with_efforts(models, id, label, None);
}

fn push_unique_cli_model_with_efforts(
    models: &mut Vec<LocalCliModel>,
    id: impl AsRef<str>,
    label: impl AsRef<str>,
    effort_levels: Option<Vec<String>>,
) {
    let id = id.as_ref().trim();
    if id.is_empty() || models.iter().any(|existing| existing.id == id) {
        return;
    }
    let label = label.as_ref().trim();
    models.push(cli_model_with_efforts(
        id,
        if label.is_empty() { id } else { label },
        effort_levels,
    ));
}

fn parse_toml_top_level_string(contents: &str, target_key: &str) -> Option<String> {
    for line in contents.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with('[') {
            break;
        }
        let Some((key, val)) = trimmed.split_once('=') else {
            continue;
        };
        if key.trim() != target_key {
            continue;
        }
        let val = val.trim();
        let unquoted = if let Some(rest) = val.strip_prefix('"') {
            rest.split('"').next().unwrap_or_default()
        } else if let Some(rest) = val.strip_prefix('\'') {
            rest.split('\'').next().unwrap_or_default()
        } else {
            val.split('#').next().unwrap_or_default().trim()
        };
        let cleaned = unquoted.trim();
        if !cleaned.is_empty() {
            return Some(cleaned.to_owned());
        }
    }
    None
}

fn expand_home_path(raw: &str, base_dir: &Path) -> PathBuf {
    if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\"))
        && let Some(home) = dirs::home_dir()
    {
        return home.join(rest);
    }
    let path = PathBuf::from(raw);
    if path.is_relative() {
        base_dir.join(path)
    } else {
        path
    }
}

fn discover_codex_in(
    codex_dir: &Path,
) -> (
    Option<String>,
    Option<String>,
    Vec<LocalCliModel>,
    Vec<String>,
) {
    let config_toml = std::fs::read_to_string(codex_dir.join("config.toml")).unwrap_or_default();
    let default_model = parse_toml_top_level_string(&config_toml, "model");
    let default_effort = parse_toml_top_level_string(&config_toml, "model_reasoning_effort")
        .and_then(|raw| super::normalize_reasoning_effort(&raw).map(str::to_owned));

    let custom_catalog = parse_toml_top_level_string(&config_toml, "model_catalog_json")
        .map(|raw| expand_home_path(&raw, codex_dir));
    let catalog_value = custom_catalog
        .as_deref()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .or_else(|| {
            std::fs::read_to_string(codex_dir.join("models_cache.json"))
                .ok()
                .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        });

    let mut entries: Vec<(i64, usize, LocalCliModel)> = Vec::new();
    let mut supported_efforts: HashSet<&'static str> = HashSet::new();

    if let Some(items) = catalog_value
        .as_ref()
        .and_then(|value| value.get("models"))
        .and_then(Value::as_array)
    {
        for (index, item) in items.iter().enumerate() {
            let Some(slug) = item
                .get("slug")
                .or_else(|| item.get("id"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|slug| !slug.is_empty())
            else {
                continue;
            };
            let visibility = item
                .get("visibility")
                .and_then(Value::as_str)
                .map(str::trim);
            let is_default = default_model.as_deref() == Some(slug);
            if visibility.is_some_and(|vis| vis != "list") && !is_default {
                continue;
            }
            let label = item
                .get("display_name")
                .or_else(|| item.get("displayName"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .unwrap_or(slug);
            let priority = item
                .get("priority")
                .and_then(Value::as_i64)
                .unwrap_or(i64::MAX);
            let model_efforts = item
                .get("supported_reasoning_levels")
                .and_then(Value::as_array)
                .map(|levels| {
                    let mut per_model = HashSet::new();
                    for level in levels {
                        if let Some(normalized) = level
                            .get("effort")
                            .and_then(Value::as_str)
                            .and_then(super::normalize_reasoning_effort)
                        {
                            supported_efforts.insert(normalized);
                            per_model.insert(normalized);
                        }
                    }
                    canonical_effort_list(&per_model)
                });
            entries.push((
                priority,
                index,
                cli_model_with_efforts(slug, label, model_efforts),
            ));
        }
    }

    entries.sort_by_key(|(priority, index, _)| (*priority, *index));
    let mut models = Vec::new();
    for (_, _, model) in entries {
        push_unique_cli_model_with_efforts(
            &mut models,
            &model.id,
            &model.label,
            model.effort_levels,
        );
    }
    if let Some(default_id) = &default_model
        && !models.iter().any(|model| model.id == *default_id)
    {
        models.insert(0, cli_model(default_id, default_id));
    }

    let mut effort_levels = canonical_effort_list(&supported_efforts);
    if effort_levels.is_empty() {
        effort_levels = ["low", "medium", "high"]
            .into_iter()
            .map(str::to_owned)
            .collect();
    }

    (default_model, default_effort, models, effort_levels)
}

fn read_json_object(path: &Path) -> Option<serde_json::Map<String, Value>> {
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str::<Value>(&raw)
        .ok()?
        .as_object()
        .cloned()
}

fn discover_claude_in(
    claude_dir: &Path,
) -> (
    Option<String>,
    Option<String>,
    Vec<LocalCliModel>,
    Vec<String>,
) {
    let mut merged = read_json_object(&claude_dir.join("settings.json")).unwrap_or_default();
    if let Some(local) = read_json_object(&claude_dir.join("settings.local.json")) {
        for key in ["model", "effortLevel"] {
            if let Some(val) = local
                .get(key)
                .and_then(Value::as_str)
                .filter(|val| !val.trim().is_empty())
            {
                merged.insert(key.into(), Value::String(val.to_owned()));
            }
        }
        if let Some(models) = local.get("availableModels").filter(|val| val.is_array()) {
            merged.insert("availableModels".into(), models.clone());
        }
        if let Some(local_env) = local.get("env").and_then(Value::as_object) {
            let env_entry = merged
                .entry("env".to_owned())
                .or_insert_with(|| Value::Object(serde_json::Map::new()));
            if !env_entry.is_object() {
                *env_entry = Value::Object(serde_json::Map::new());
            }
            if let Some(base_env) = env_entry.as_object_mut() {
                for (k, v) in local_env {
                    base_env.insert(k.clone(), v.clone());
                }
            }
        }
    }

    let env = merged.get("env").and_then(Value::as_object);
    let env_str = |key: &str| -> Option<String> {
        env.and_then(|map| map.get(key))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|val| !val.is_empty())
            .map(str::to_owned)
    };

    let top_model = merged
        .get("model")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|val| !val.is_empty())
        .map(str::to_owned);
    let env_model = env_str("ANTHROPIC_MODEL");
    let default_model = top_model.or_else(|| env_model.clone());

    let default_effort = merged
        .get("effortLevel")
        .and_then(Value::as_str)
        .and_then(super::normalize_reasoning_effort)
        .or_else(|| {
            env_str("CLAUDE_CODE_EFFORT_LEVEL")
                .as_deref()
                .and_then(super::normalize_reasoning_effort)
        })
        .map(str::to_owned);

    let mut available_models = Vec::new();
    if let Some(items) = merged.get("availableModels").and_then(Value::as_array) {
        for item in items {
            if let Some(id) = item.as_str() {
                push_unique_cli_model(&mut available_models, id, id);
            } else if let Some(id) = item
                .get("id")
                .or_else(|| item.get("name"))
                .and_then(Value::as_str)
            {
                let label = item
                    .get("displayName")
                    .or_else(|| item.get("display_name"))
                    .or_else(|| item.get("label"))
                    .and_then(Value::as_str)
                    .unwrap_or(id);
                push_unique_cli_model(&mut available_models, id, label);
            }
        }
    }

    let opus_model = env_str("ANTHROPIC_DEFAULT_OPUS_MODEL");
    let sonnet_model = env_str("ANTHROPIC_DEFAULT_SONNET_MODEL");
    let haiku_model = env_str("ANTHROPIC_DEFAULT_HAIKU_MODEL");
    let fast_model = env_str("ANTHROPIC_SMALL_FAST_MODEL");
    let base_url = env_str("ANTHROPIC_BASE_URL");

    let has_custom_config = !available_models.is_empty()
        || env_model.is_some()
        || opus_model.is_some()
        || sonnet_model.is_some()
        || haiku_model.is_some()
        || fast_model.is_some()
        || base_url
            .as_deref()
            .is_some_and(|url| !url.to_ascii_lowercase().contains("anthropic.com"));

    let mut models = available_models;
    if let Some(model) = &default_model {
        push_unique_cli_model(&mut models, model, model);
    }
    for extra in [opus_model, sonnet_model, haiku_model, fast_model]
        .into_iter()
        .flatten()
    {
        push_unique_cli_model(&mut models, &extra, &extra);
    }

    if !has_custom_config {
        for (id, label) in [
            ("sonnet", "Claude Sonnet"),
            ("opus", "Claude Opus"),
            ("haiku", "Claude Haiku"),
        ] {
            push_unique_cli_model(&mut models, id, label);
        }
    }

    let effort_levels = ["low", "medium", "high", "xhigh", "max"]
        .into_iter()
        .map(str::to_owned)
        .collect();

    (default_model, default_effort, models, effort_levels)
}

fn discover_gemini_in(gemini_dir: &Path) -> (Option<String>, Vec<LocalCliModel>) {
    let settings = read_json_object(&gemini_dir.join("settings.json"))
        .or_else(|| read_json_object(&gemini_dir.join("config").join("settings.json")));
    let default_model = settings.as_ref().and_then(|map| {
        map.get("model").and_then(|val| {
            val.as_str()
                .or_else(|| val.get("name").and_then(Value::as_str))
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        })
    });
    let mut models = Vec::new();
    if let Some(model) = &default_model {
        push_unique_cli_model(&mut models, model, model);
    }
    for id in [
        "gemini-2.5-pro",
        "gemini-2.5-flash",
        "gemini-2.5-flash-lite",
    ] {
        push_unique_cli_model(&mut models, id, id);
    }
    (default_model, models)
}

fn discover_agy_in(agy_dir: &Path) -> (Option<String>, Option<String>, Vec<String>) {
    let settings = read_json_object(&agy_dir.join("settings.json"));
    let default_model = settings.as_ref().and_then(|map| {
        map.get("model")
            .or_else(|| map.get("defaultModel"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    });
    let default_effort = settings.as_ref().and_then(|map| {
        map.get("effort")
            .or_else(|| map.get("effortLevel"))
            .or_else(|| map.get("reasoningEffort"))
            .and_then(Value::as_str)
            .and_then(super::normalize_reasoning_effort)
            .map(str::to_owned)
    });
    let effort_levels = ["low", "medium", "high", "xhigh"]
        .into_iter()
        .map(str::to_owned)
        .collect();
    (default_model, default_effort, effort_levels)
}

fn split_agy_model_effort(id: &str) -> (&str, Option<&'static str>) {
    let lower = id.to_ascii_lowercase();
    for (suffix, canonical) in [
        ("-xhigh", "xhigh"),
        ("-medium", "medium"),
        ("-high", "high"),
        ("-low", "low"),
        ("-max", "max"),
    ] {
        if lower.ends_with(suffix) && id.len() > suffix.len() {
            return (&id[..id.len() - suffix.len()], Some(canonical));
        }
    }
    (id, None)
}

fn strip_label_effort_suffix(label: &str, effort: &str) -> String {
    let trimmed = label.trim();
    if let Some(open) = trimmed.rfind('(')
        && trimmed.ends_with(')')
    {
        let inner = trimmed[open + 1..trimmed.len() - 1].trim();
        if super::normalize_reasoning_effort(inner) == Some(effort) {
            return trimmed[..open].trim().to_owned();
        }
    }
    trimmed.to_owned()
}

fn strip_ansi_csi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            while let Some(&next) = chars.peek() {
                chars.next();
                if ('\x40'..='\x7e').contains(&next) {
                    break;
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

fn parse_agy_models(output: &str) -> Vec<LocalCliModel> {
    let mut models: Vec<LocalCliModel> = Vec::new();
    for raw_line in output.lines() {
        let segment = raw_line.rsplit('\r').next().unwrap_or(raw_line);
        let cleaned = strip_ansi_csi(segment);
        let trimmed = cleaned.trim();
        if trimmed.is_empty() || trimmed.starts_with("Fetching") || trimmed.starts_with("Error:") {
            continue;
        }
        let Some((raw_id, raw_label)) = trimmed
            .split_once('\t')
            .or_else(|| trimmed.split_once("  "))
        else {
            continue;
        };
        let id = raw_id.trim();
        if id.is_empty()
            || !id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':' | '/'))
        {
            continue;
        }
        let (base_id, maybe_effort) = split_agy_model_effort(id);
        let clean_label = match maybe_effort {
            Some(eff) => strip_label_effort_suffix(raw_label, eff),
            None => raw_label.trim().to_owned(),
        };
        let clean_label = if clean_label.is_empty() {
            base_id.to_owned()
        } else {
            clean_label
        };
        if let Some(existing) = models.iter_mut().find(|model| model.id == base_id) {
            if let Some(eff) = maybe_effort {
                let levels = existing.effort_levels.get_or_insert_with(Vec::new);
                if !levels.iter().any(|level| level == eff) {
                    levels.push(eff.to_owned());
                }
            }
        } else {
            let levels = maybe_effort
                .into_iter()
                .map(str::to_owned)
                .collect::<Vec<_>>();
            models.push(cli_model_with_efforts(base_id, clean_label, Some(levels)));
        }
    }
    for model in &mut models {
        if let Some(levels) = &mut model.effort_levels {
            levels.sort_by_key(|level| {
                EFFORT_ORDER
                    .iter()
                    .position(|&known| known == level)
                    .unwrap_or(usize::MAX)
            });
            levels.dedup();
        }
    }
    models
}

fn safe_cli_cwd() -> Option<PathBuf> {
    let cwd = std::env::current_dir().ok()?;
    if cwd.parent().is_none() {
        dirs::home_dir()
    } else {
        None
    }
}

fn is_transient_agy_error(stderr: &str) -> bool {
    let lower = stderr.to_ascii_lowercase();
    let preflight = lower.contains("eligibility check failed")
        || lower.contains("loadcodeassist")
        || lower.contains("fetchavailablemodels");
    let transport_drop = lower.contains(": eof")
        || lower.contains("unexpected eof")
        || lower.contains("connection reset")
        || lower.contains("broken pipe")
        || lower.contains("tls handshake timeout")
        || lower.contains("context deadline exceeded");
    preflight && transport_drop
}

fn configure_background_command(command: &mut Command) {
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    let _ = command;
}

fn configure_local_cli_command(command: &mut Command, executable: &Path) {
    configure_background_command(command);
    #[cfg(windows)]
    if tool_name(executable).eq_ignore_ascii_case("agy") {
        // Antigravity CLI spawns a detached background update check on its
        // first run in a while; the child has no console and Windows 11 hands
        // it to Windows Terminal, flashing a visible window. agy only treats
        // the literal value "true" as disabled ("1" is ignored), so disable
        // that check for app-launched sessions; running agy in a terminal
        // still updates it normally.
        command.env("AGY_CLI_DISABLE_AUTO_UPDATE", "true");
    }
    #[cfg(not(windows))]
    let _ = executable;
}

async fn discover_agy_models(executable: &Path) -> Option<Vec<LocalCliModel>> {
    use std::time::Duration;

    let path = local_cli_path(false).await;
    let cwd = safe_cli_cwd();
    for attempt in 1..=2 {
        let mut command = Command::new(executable);
        configure_local_cli_command(&mut command, executable);
        command
            .arg("models")
            .env("PATH", &path)
            .stdin(Stdio::null())
            .kill_on_drop(true);
        if let Some(dir) = &cwd {
            command.current_dir(dir);
        }
        if let Ok(Ok(output)) =
            tokio::time::timeout(Duration::from_secs(10), command.output()).await
            && output.status.success()
        {
            let mut models = parse_agy_models(&String::from_utf8_lossy(&output.stdout));
            if models.is_empty() {
                models = parse_agy_models(&String::from_utf8_lossy(&output.stderr));
            }
            if !models.is_empty() {
                if let Ok(mut cache) = AGY_MODEL_EFFORTS.lock() {
                    for model in &models {
                        if let Some(levels) = &model.effort_levels {
                            cache.insert(model.id.clone(), levels.clone());
                        }
                    }
                }
                return Some(models);
            }
        }
        if attempt < 2 {
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }
    None
}

fn env_dir_or_home(var: &str, default_subdir: &str) -> Option<PathBuf> {
    if let Some(val) = std::env::var_os(var)
        && !val.is_empty()
    {
        return Some(PathBuf::from(val));
    }
    dirs::home_dir().map(|home| home.join(default_subdir))
}

fn parse_ollama_list(output: &str) -> Vec<LocalCliModel> {
    let mut models = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let name = trimmed.split_whitespace().next().unwrap_or_default();
        if name.is_empty() || name.eq_ignore_ascii_case("NAME") {
            continue;
        }
        if !models
            .iter()
            .any(|existing: &LocalCliModel| existing.id == name)
        {
            models.push(cli_model(name, name));
        }
    }
    models
}

async fn discover_ollama_models(executable: &Path) -> Option<Vec<LocalCliModel>> {
    use std::time::Duration;

    let mut command = Command::new(executable);
    configure_background_command(&mut command);
    command
        .arg("list")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let Ok(Ok(output)) = tokio::time::timeout(Duration::from_secs(2), command.output()).await
    else {
        return None;
    };
    if !output.status.success() {
        return None;
    }
    Some(parse_ollama_list(&String::from_utf8_lossy(&output.stdout)))
}

fn discover_fast(path: &OsStr) -> Vec<LocalCliOption> {
    let mut options = discover_in(path);
    for option in &mut options {
        if option.path.is_none() {
            continue;
        }
        let program = option
            .command
            .split_ascii_whitespace()
            .next()
            .unwrap_or_default();
        match program {
            "codex" => {
                if let Some(dir) = env_dir_or_home("CODEX_HOME", ".codex") {
                    let (default_model, default_effort, models, effort_levels) =
                        discover_codex_in(&dir);
                    option.default_model = default_model;
                    option.default_effort = default_effort;
                    option.models = models;
                    option.effort_levels = effort_levels;
                }
            }
            "claude" => {
                if let Some(dir) = env_dir_or_home("CLAUDE_CONFIG_DIR", ".claude") {
                    let (default_model, default_effort, models, effort_levels) =
                        discover_claude_in(&dir);
                    option.default_model = default_model;
                    option.default_effort = default_effort;
                    option.models = models;
                    option.effort_levels = effort_levels;
                }
            }
            "agy" => {
                if let Some(dir) =
                    env_dir_or_home("ANTIGRAVITY_CLI_HOME", ".gemini/antigravity-cli")
                {
                    let (default_model, default_effort, effort_levels) = discover_agy_in(&dir);
                    option.default_model = default_model;
                    option.default_effort = default_effort;
                    option.effort_levels = effort_levels;
                }
            }
            "gemini" => {
                if let Some(dir) = env_dir_or_home("GEMINI_HOME", ".gemini") {
                    let (default_model, models) = discover_gemini_in(&dir);
                    option.default_model = default_model;
                    option.models = models;
                }
            }
            _ => {}
        }
    }
    options
}

async fn enrich_subprocess_models(mut options: Vec<LocalCliOption>) -> Vec<LocalCliOption> {
    let agy_exe = options
        .iter()
        .find(|option| option.command == "agy")
        .and_then(|option| option.path.clone());
    let ollama_exe = options
        .iter()
        .find(|option| option.command.starts_with("ollama"))
        .and_then(|option| option.path.clone());

    let (agy_models, ollama_models) = tokio::join!(
        async {
            match agy_exe.as_deref() {
                Some(exe) => discover_agy_models(exe).await,
                None => None,
            }
        },
        async {
            match ollama_exe.as_deref() {
                Some(exe) => discover_ollama_models(exe).await,
                None => None,
            }
        }
    );

    if let Some(models) = agy_models
        && let Some(option) = options.iter_mut().find(|option| option.command == "agy")
    {
        let mut union_efforts: HashSet<&'static str> = HashSet::new();
        for model in &models {
            if let Some(levels) = &model.effort_levels {
                for level in levels {
                    if let Some(canonical) = super::normalize_reasoning_effort(level) {
                        union_efforts.insert(canonical);
                    }
                }
            }
        }
        if !union_efforts.is_empty() {
            option.effort_levels = canonical_effort_list(&union_efforts);
        }
        option.models = models;
        if let Some(default_id) = &option.default_model
            && !option.models.iter().any(|model| model.id == *default_id)
        {
            option.models.insert(0, cli_model(default_id, default_id));
        }
    }
    if let Some(models) = ollama_models
        && let Some(option) = options
            .iter_mut()
            .find(|option| option.command.starts_with("ollama"))
    {
        option.models = models;
    }
    options
}

async fn discover_with_models(path: &OsStr) -> Vec<LocalCliOption> {
    enrich_subprocess_models(discover_fast(path)).await
}

fn discover_in(path: &OsStr) -> Vec<LocalCliOption> {
    LOCAL_CLI_PRESETS
        .iter()
        .map(|&(label, command)| {
            let program = command.split_ascii_whitespace().next().expect("CLI preset");
            let supports_effort = matches!(program, "codex" | "claude" | "agy");
            LocalCliOption {
                label,
                command,
                path: which::which_in(program, Some(path), ".").ok(),
                default_model: None,
                default_effort: None,
                models: Vec::new(),
                effort_levels: Vec::new(),
                supports_effort,
            }
        })
        .collect()
}

/// Share the same fallback policy between the UI and command execution.
/// A custom command always refers to the exact executable chosen by the user.
pub fn preferred_local_cli<'a>(
    command: &str,
    options: &'a [LocalCliOption],
) -> Option<&'a LocalCliOption> {
    let command = command.trim();
    if !command.is_empty()
        && !LOCAL_CLI_PRESETS
            .iter()
            .any(|&(_, preset)| preset == command)
    {
        return None;
    }
    options
        .iter()
        .find(|option| option.command == command && option.path.is_some())
        .or_else(|| options.iter().find(|option| option.path.is_some()))
}

fn command_words(command: &str) -> Result<Vec<String>, shell_words::ParseError> {
    // Unquoted paths entered on Windows use literal backslashes, while shell_words
    // treats those as escapes. Keep the executable separate from its options.
    #[cfg(windows)]
    {
        let command = command.trim();
        let (program, args) = command
            .split_once(char::is_whitespace)
            .unwrap_or((command, ""));
        if program.contains('\\') && !program.starts_with(['\'', '"']) {
            let mut words = vec![program.to_owned()];
            words.extend(shell_words::split(args)?);
            return Ok(words);
        }
    }
    shell_words::split(command)
}

fn tool_name(program: &Path) -> &str {
    let name = program
        .file_name()
        .and_then(OsStr::to_str)
        .unwrap_or_default();
    match name.rsplit_once('.') {
        Some((stem, suffix))
            if matches!(suffix.to_ascii_lowercase().as_str(), "exe" | "cmd" | "bat") =>
        {
            stem
        }
        _ => name,
    }
}

pub fn local_cli_supports_images(command: &str) -> bool {
    if command.trim().is_empty() {
        return true;
    }
    command_words(command).is_ok_and(|words| {
        words.first().is_some_and(|program| {
            let name = tool_name(Path::new(program));
            LOCAL_CLI_PRESETS.iter().any(|(label, cmd)| {
                let preset_bin = cmd.split_ascii_whitespace().next().unwrap_or_default();
                name.eq_ignore_ascii_case(label) || name.eq_ignore_ascii_case(preset_bin)
            })
        })
    })
}

async fn resolve_cli(command: &str, refresh: bool) -> Result<LocalCli, CoreError> {
    let cwd =
        std::env::current_dir().map_err(|err| ai_error(format!("无法读取当前目录：{err}")))?;
    let path = local_cli_path(refresh).await;
    let (executable, arguments) = find_cli(command, &path, &cwd)?;
    Ok(LocalCli {
        executable,
        arguments,
        path,
    })
}

fn find_cli(command: &str, path: &OsStr, cwd: &Path) -> Result<(PathBuf, Vec<String>), CoreError> {
    if let Some(option) = preferred_local_cli(command, &discover_in(path))
        && let Some(executable) = &option.path
    {
        let args = option
            .command
            .split_ascii_whitespace()
            .skip(1)
            .map(str::to_owned)
            .collect();
        return Ok((executable.clone(), args));
    }
    let words = command_words(command).map_err(|_| ai_error("本地 CLI 命令格式无效。"))?;
    let Some((program, arguments)) = words.split_first() else {
        return Err(ai_error(
            "未找到 Codex、Claude、Antigravity、Gemini 或 Ollama。请在 AI 设置填写本地 CLI 的可执行文件路径。",
        ));
    };
    let executable = which::which_in(program, Some(path), cwd).map_err(|_| {
        ai_error(format!(
            "找不到本地 CLI「{}」。请在 AI 设置检查命令或填写可执行文件的完整路径。",
            redact(program)
        ))
    })?;

    Ok((executable, arguments.to_vec()))
}

pub(super) async fn local_cli_path(refresh: bool) -> OsString {
    // Cache search directories only. Recheck that executables still exist on every lookup.
    static CACHE: Mutex<Option<OsString>> = Mutex::const_new(None);
    let mut cached = CACHE.lock().await;
    if !refresh && let Some(path) = cached.as_ref() {
        return path.clone();
    }
    let path = build_cli_path().await;
    *cached = Some(path.clone());
    path
}

async fn build_cli_path() -> OsString {
    let inherited = std::env::var_os("PATH").unwrap_or_default();
    let mut dirs = std::env::split_paths(&inherited).collect::<Vec<_>>();
    #[cfg(unix)]
    dirs.extend(
        [
            "/opt/homebrew/bin",
            "/usr/local/bin",
            "/usr/bin",
            "/bin",
            "/opt/homebrew/sbin",
        ]
        .map(PathBuf::from),
    );
    if let Some(home) = dirs::home_dir() {
        dirs.push(home.join(".local/bin"));
        dirs.push(home.join("go/bin"));
    }
    #[cfg(windows)]
    if let Some(app_data) = dirs::config_dir() {
        dirs.push(app_data.join("npm"));
    }
    #[cfg(unix)]
    {
        let shell = kun_terminal::default_shell_command();
        let program = Path::new(&shell.get_argv()[0]);
        let base = shell.get_env("PATH").unwrap_or(&inherited);
        if let Some(login) = shell_path(program, shell.get_cwd().map(Path::new), base).await {
            dirs.extend(std::env::split_paths(&login));
        }
    }
    let mut seen = HashSet::new();
    let paths = dirs
        .into_iter()
        .filter(|dir| dir.is_absolute() && seen.insert(dir.clone()));
    std::env::join_paths(paths).unwrap_or(inherited)
}

#[cfg(unix)]
async fn shell_path(shell: &Path, cwd: Option<&Path>, inherited: &OsStr) -> Option<OsString> {
    use std::os::unix::ffi::OsStringExt;
    use std::time::Duration;

    // A login shell picks up version managers, even when the desktop starts with a minimal PATH.
    // Delimit the exported PATH so startup banners do not become search directories.
    const MARKER: &[u8] = b"\0kunterminal-path\0";
    let name = shell.file_name()?.to_str()?;
    if !matches!(name, "zsh" | "bash" | "sh" | "dash" | "ksh" | "fish") {
        return None;
    }
    let mut command = Command::new(shell);
    command
        .args([
            "-ilc",
            r"printf '\000kunterminal-path\000'; /usr/bin/printenv PATH; printf '\000'",
        ])
        .env("PATH", inherited)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    let output = tokio::time::timeout(Duration::from_secs(2), command.output())
        .await
        .ok()?
        .ok()?;
    let marker = output
        .stdout
        .windows(MARKER.len())
        .rposition(|part| part == MARKER)?;
    let path = &output.stdout[marker + MARKER.len()..];
    let path = path.split(|byte| *byte == 0).next()?.strip_suffix(b"\n")?;
    (!path.is_empty()).then(|| OsString::from_vec(path.to_vec()))
}

pub(super) async fn call_cli(
    provider: AIProviderSettings,
    request: ChatRequest,
) -> Result<String, CoreError> {
    call_cli_inner(provider, request, None).await
}

pub(super) async fn call_cli_stream(
    provider: AIProviderSettings,
    request: ChatRequest,
    sink: &async_channel::Sender<StreamEvent>,
) -> Result<String, CoreError> {
    call_cli_inner(provider, request, Some(sink)).await
}

async fn call_cli_inner(
    provider: AIProviderSettings,
    request: ChatRequest,
    sink: Option<&async_channel::Sender<StreamEvent>>,
) -> Result<String, CoreError> {
    if !request.attachments.is_empty() && !local_cli_supports_images(&provider.local_command) {
        return Err(ai_error("当前本地 CLI 不支持图片输入。"));
    }
    let cli = resolve_cli(&provider.local_command, false).await?;
    complete_local_inner(
        cli,
        &provider.local_model,
        &provider.reasoning_effort,
        request,
        sink,
    )
    .await
}

#[cfg(test)]
async fn complete_local(
    cli: LocalCli,
    model: &str,
    effort: &str,
    request: ChatRequest,
) -> Result<String, CoreError> {
    complete_local_inner(cli, model, effort, request, None).await
}

async fn complete_local_inner(
    mut cli: LocalCli,
    model: &str,
    effort: &str,
    mut request: ChatRequest,
    sink: Option<&async_channel::Sender<StreamEvent>>,
) -> Result<String, CoreError> {
    let tools_enabled = request.enable_tools;
    tools::describe(&mut request);
    let attachments = std::mem::take(&mut request.attachments);
    let mut content = messages(request)
        .iter()
        .filter_map(|message| {
            Some(format!(
                "{}:\n{}",
                message.get("role")?.as_str()?,
                message.get("content")?.as_str()?
            ))
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    let images = if attachments.is_empty() {
        None
    } else {
        let files = tokio::task::spawn_blocking(move || images::LocalImages::write(attachments))
            .await
            .map_err(|err| ai_error(format!("处理本地图片失败：{err}")))??;
        content.push_str("\n\n本地图片文件路径：");
        for path in &files.paths {
            content.push_str("\n- ");
            content.push_str(&path.to_string_lossy());
        }
        Some(files)
    };
    let paths = images
        .as_ref()
        .map(|files| files.paths.as_slice())
        .unwrap_or_default();
    prepare_arguments_with_options(&cli.executable, &mut cli.arguments, paths, model, effort);
    if tool_name(&cli.executable).eq_ignore_ascii_case("codex") {
        tools::isolate_codex(&mut cli).await?;
    }
    let first = run_local_prompt(&cli, &content, sink).await?;
    let result = if tools_enabled && tools::needs_tool_format_retry(&first) {
        let retry_content = tools::format_retry_prompt(&content, &first);
        // Do not stream the correction attempt onto the previous buffer; the
        // final StreamEvent::Done replaces streaming_text cleanly.
        match run_local_prompt(&cli, &retry_content, None).await {
            Ok(corrected) if !corrected.trim().is_empty() => Ok(corrected),
            _ => Ok(first),
        }
    } else {
        Ok(first)
    };
    drop(images);
    result
}

async fn run_local_prompt(
    base_cli: &LocalCli,
    content: &str,
    sink: Option<&async_channel::Sender<StreamEvent>>,
) -> Result<String, CoreError> {
    let mut cli = LocalCli {
        executable: base_cli.executable.clone(),
        arguments: base_cli.arguments.clone(),
        path: base_cli.path.clone(),
    };
    let stdin_content = if tool_name(&cli.executable).eq_ignore_ascii_case("agy")
        && !has_flag(&cli.arguments, &["-p", "--print", "--prompt"])
    {
        cli.arguments.push(format!("--print={content}"));
        String::new()
    } else {
        content.to_owned()
    };
    run_cli_with_sink(cli, stdin_content, sink).await
}

fn has_flag(args: &[String], names: &[&str]) -> bool {
    args.iter().any(|arg| {
        let flag = arg.split_once('=').map_or(arg.as_str(), |(name, _)| name);
        names.contains(&flag)
    })
}

fn clamp_effort_to_allowed(requested: &str, allowed: &[String]) -> Option<&'static str> {
    if allowed.is_empty() {
        return None;
    }
    let req = super::normalize_reasoning_effort(requested)?;
    if allowed.iter().any(|level| level == req) {
        return Some(req);
    }
    let rank = |level: &str| {
        EFFORT_ORDER
            .iter()
            .position(|&known| known == level)
            .unwrap_or(usize::MAX)
    };
    let req_rank = rank(req);
    let mut best: Option<&'static str> = None;
    let mut best_rank = 0;
    for level in allowed {
        if let Some(canonical) = super::normalize_reasoning_effort(level) {
            let r = rank(canonical);
            if r <= req_rank && (best.is_none() || r > best_rank) {
                best = Some(canonical);
                best_rank = r;
            }
        }
    }
    if best.is_some() {
        return best;
    }
    allowed
        .iter()
        .filter_map(|level| super::normalize_reasoning_effort(level))
        .min_by_key(|level| rank(level))
}

fn agy_allowed_efforts(base_model: &str) -> Vec<String> {
    if base_model.is_empty() {
        return Vec::new();
    }
    if let Ok(cache) = AGY_MODEL_EFFORTS.lock()
        && let Some(levels) = cache.get(base_model)
    {
        return levels.clone();
    }
    let lower = base_model.to_ascii_lowercase();
    if lower.contains("orchestrator") {
        Vec::new()
    } else if lower.starts_with("claude-") || lower.contains("carbon") {
        ["low", "medium", "high"]
            .into_iter()
            .map(str::to_owned)
            .collect()
    } else {
        ["low", "medium", "high", "xhigh"]
            .into_iter()
            .map(str::to_owned)
            .collect()
    }
}

#[cfg(test)]
fn prepare_arguments(executable: &Path, args: &mut Vec<String>, images: &[PathBuf]) {
    prepare_arguments_with_options(executable, args, images, "", "");
}

fn prepare_arguments_with_options(
    executable: &Path,
    args: &mut Vec<String>,
    images: &[PathBuf],
    model: &str,
    effort: &str,
) {
    let model = model.trim();
    let effort = super::normalize_reasoning_effort(effort).unwrap_or_default();
    let image_dir = images.first().and_then(|path| path.parent());
    match tool_name(executable).to_ascii_lowercase().as_str() {
        "codex" => {
            let explicit_exec = matches!(args.first().map(String::as_str), Some("exec" | "e"));
            let simple_exec = args == &["exec"] || args == &["exec", "-"];
            let stdin = args.last().is_some_and(|arg| arg == "-");
            if stdin {
                args.pop();
            }
            if !explicit_exec {
                args.insert(0, "exec".into());
            }
            if !effort.is_empty() && !args.iter().any(|a| a.contains("model_reasoning_effort")) {
                args.splice(
                    1..1,
                    ["-c".into(), format!("model_reasoning_effort=\"{effort}\"")],
                );
            }
            if !model.is_empty() && !has_flag(args, &["-m", "--model"]) {
                args.splice(1..1, ["-m".into(), model.to_owned()]);
            }
            if !explicit_exec || simple_exec {
                if !has_flag(args, &["--sandbox", "-s"]) {
                    args.extend(["--sandbox".into(), "read-only".into()]);
                }
                if !has_flag(args, &["--skip-git-repo-check"]) {
                    args.push("--skip-git-repo-check".into());
                }
            }
            for image in images {
                args.extend(["--image".into(), image.to_string_lossy().into_owned()]);
            }
            if stdin || !explicit_exec || simple_exec {
                args.push("-".into());
            }
        }
        "claude" => {
            if !has_flag(args, &["-p", "--print"]) {
                args.push("-p".into());
            }
            if !has_flag(args, &["--tools"]) {
                let tools = if images.is_empty() { "" } else { "Read" };
                args.extend(["--tools".into(), tools.into()]);
            }
            if !has_flag(args, &["--strict-mcp-config"]) {
                args.push("--strict-mcp-config".into());
            }
            if !model.is_empty() && !has_flag(args, &["--model"]) {
                args.extend(["--model".into(), model.to_owned()]);
            }
            if !effort.is_empty() && !has_flag(args, &["--effort"]) {
                args.extend(["--effort".into(), effort.to_owned()]);
            }
            if let Some(dir) = image_dir {
                args.extend(["--add-dir".into(), dir.to_string_lossy().into_owned()]);
            }
        }
        "agy" => {
            let (base_model, suffix_effort) = split_agy_model_effort(model);
            if !has_flag(args, &["-p", "--print", "--prompt"]) {
                if !has_flag(args, &["--disable-slash-commands"]) {
                    args.push("--disable-slash-commands".into());
                }
                if !has_flag(args, &["--output-format"]) {
                    args.extend(["--output-format".into(), "text".into()]);
                }
                if !has_flag(args, &["--sandbox"]) {
                    args.push("--sandbox".into());
                }
            }
            if !base_model.is_empty() && !has_flag(args, &["--model"]) {
                args.extend(["--model".into(), base_model.to_owned()]);
            }
            let requested_effort = if !effort.is_empty() {
                effort
            } else {
                suffix_effort.unwrap_or_default()
            };
            if !requested_effort.is_empty() && !has_flag(args, &["--effort"]) {
                let allowed = agy_allowed_efforts(base_model);
                if let Some(clamped) = clamp_effort_to_allowed(requested_effort, &allowed) {
                    args.extend(["--effort".into(), clamped.to_owned()]);
                }
            }
            if let Some(dir) = image_dir {
                args.extend(["--add-dir".into(), dir.to_string_lossy().into_owned()]);
            }
        }
        "gemini" => {
            if !has_flag(args, &["-p", "--prompt"]) {
                if !has_flag(args, &["--approval-mode"]) {
                    args.extend(["--approval-mode".into(), "default".into()]);
                }
                args.extend(["-p".into(), "Respond to the input on stdin.".into()]);
            }
            if !model.is_empty() && !has_flag(args, &["-m", "--model"]) {
                args.extend(["-m".into(), model.to_owned()]);
            }
            if let Some(dir) = image_dir {
                args.extend([
                    "--include-directories".into(),
                    dir.to_string_lossy().into_owned(),
                ]);
            }
        }
        "ollama" => {
            if !model.is_empty() {
                if args.first().map(String::as_str) == Some("run") && args.len() >= 2 {
                    args[1] = model.to_owned();
                } else if args.is_empty() {
                    args.extend(["run".into(), model.to_owned()]);
                }
            } else if args.is_empty() {
                args.extend(["run".into(), "qwen2.5-coder:7b".into()]);
            }
        }
        _ => {}
    }
}

enum CliRunError {
    ExitFailure {
        status: std::process::ExitStatus,
        stderr: String,
        stdout_empty: bool,
    },
    Other(CoreError),
}

#[cfg(test)]
async fn run_cli(cli: LocalCli, content: String) -> Result<String, CoreError> {
    run_cli_with_sink(cli, content, None).await
}

async fn run_cli_with_sink(
    cli: LocalCli,
    content: String,
    sink: Option<&async_channel::Sender<StreamEvent>>,
) -> Result<String, CoreError> {
    let is_agy = tool_name(&cli.executable).eq_ignore_ascii_case("agy");
    let max_attempts: usize = if is_agy { 4 } else { 1 };
    for attempt in 1..=max_attempts {
        match run_cli_once(&cli, &content, sink).await {
            Ok(reply) => return Ok(reply),
            Err(CliRunError::ExitFailure {
                stderr,
                stdout_empty,
                ..
            }) if is_agy
                && attempt < max_attempts
                && stdout_empty
                && is_transient_agy_error(&stderr) =>
            {
                tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            }
            Err(CliRunError::ExitFailure { status, stderr, .. }) => {
                return Err(ai_error(format!(
                    "本地 CLI 退出（{status}）。{}",
                    redact(&stderr),
                )));
            }
            Err(CliRunError::Other(err)) => return Err(err),
        }
    }
    Err(ai_error("本地 CLI 执行失败。"))
}

async fn run_cli_once(
    cli: &LocalCli,
    content: &str,
    sink: Option<&async_channel::Sender<StreamEvent>>,
) -> Result<String, CliRunError> {
    let mut command = Command::new(&cli.executable);
    configure_local_cli_command(&mut command, &cli.executable);
    command
        .args(&cli.arguments)
        .env("PATH", &cli.path)
        .stdin(if content.is_empty() {
            Stdio::null()
        } else {
            Stdio::piped()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(dir) = safe_cli_cwd() {
        command.current_dir(dir);
    }
    let mut child = command.spawn().map_err(|err| {
        // An argument-based CLI can hit the OS command-line limit well
        // before it fills the selected model's context window.
        if cli.arguments.iter().any(|arg| arg.starts_with("--print="))
            && matches!((cfg!(windows), err.raw_os_error()), (true, Some(206)) | (false, Some(7)))
        {
            return CliRunError::Other(ai_error(
                "本地 CLI 的命令行长度超限，请压缩历史或调低上下文与会话中的工具预算和历史轮数。",
            ));
        }
        CliRunError::Other(ai_error(format!(
            "无法启动本地 CLI「{}」：{err}",
            cli.executable.display()
        )))
    })?;
    let stdin = child.stdin.take();
    let mut output = child.stdout.take().expect("piped stdout");
    let errors = child.stderr.take().expect("piped stderr");
    let mut stdout = Vec::new();
    let (write, (), stderr) = tokio::try_join!(
        async move {
            let result = if let Some(mut input) = stdin {
                input.write_all(content.as_bytes()).await
            } else {
                Ok(())
            };
            Ok::<std::io::Result<()>, CliRunError>(result)
        },
        async {
            let mut buf = [0u8; 2048];
            let mut emitted_len = 0usize;
            loop {
                let n = output
                    .read(&mut buf)
                    .await
                    .map_err(|err| CliRunError::Other(ai_error(err.to_string())))?;
                if n == 0 {
                    break;
                }
                stdout.extend_from_slice(&buf[..n]);
                if stdout.len() > RESPONSE_LIMIT {
                    return Err(CliRunError::Other(ai_error("本地 CLI 的回复超限。")));
                }
                if let Some(tx) = sink {
                    let slice = &stdout[emitted_len..];
                    match std::str::from_utf8(slice) {
                        Ok(valid) if !valid.is_empty() => {
                            let _ = tx.try_send(StreamEvent::Delta(redact(valid)));
                            emitted_len = stdout.len();
                        }
                        Err(err) if err.valid_up_to() > 0 => {
                            if let Ok(valid) = std::str::from_utf8(&slice[..err.valid_up_to()]) {
                                let _ = tx.try_send(StreamEvent::Delta(redact(valid)));
                            }
                            emitted_len += err.valid_up_to();
                        }
                        _ => {}
                    }
                }
            }
            Ok(())
        },
        async {
            read_error_tail(errors)
                .await
                .map_err(|err| CliRunError::Other(ai_error(err.to_string())))
        },
    )?;
    let status = child
        .wait()
        .await
        .map_err(|err| CliRunError::Other(ai_error(err.to_string())))?;
    if !status.success() {
        return Err(CliRunError::ExitFailure {
            status,
            stderr: String::from_utf8_lossy(&stderr).into_owned(),
            stdout_empty: String::from_utf8_lossy(&stdout).trim().is_empty(),
        });
    }
    write.map_err(|err| CliRunError::Other(ai_error(err.to_string())))?;
    let reply = String::from_utf8_lossy(&stdout);
    if reply.trim().is_empty() {
        return Err(CliRunError::Other(ai_error(
            "本地 CLI 未返回内容，请检查命令参数和模型配置。",
        )));
    }
    Ok(reply.trim().into())
}

async fn read_error_tail(mut errors: ChildStderr) -> std::io::Result<Vec<u8>> {
    let mut tail = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let count = errors.read(&mut chunk).await?;
        if count == 0 {
            return Ok(tail);
        }
        let excess = (tail.len() + count).saturating_sub(STDERR_LIMIT);
        tail.drain(..excess);
        tail.extend_from_slice(&chunk[..count]);
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::ai::Attachment;
    use std::os::unix::fs::PermissionsExt;

    fn write_executable(directory: &Path, name: &str, source: &str) -> PathBuf {
        let path = directory.join(name);
        std::fs::write(&path, source).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        path
    }

    #[test]
    fn detects_cli_by_priority_and_accepts_a_saved_tool_name() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().as_os_str();
        assert!(find_cli("", path, directory.path()).is_err());

        let claude = write_executable(directory.path(), "claude", "#!/bin/sh\n");
        assert_eq!(find_cli("", path, directory.path()).unwrap().0, claude);
        assert_eq!(find_cli("codex", path, directory.path()).unwrap().0, claude);
        assert!(find_cli("codex --model custom", path, directory.path()).is_err());

        let codex = write_executable(directory.path(), "codex", "#!/bin/sh\n");
        let options = discover_in(path);
        assert_eq!(options.len(), 5);
        assert_eq!(options[0].path.as_ref(), Some(&codex));
        assert_eq!(options[1].path.as_ref(), Some(&claude));
        assert!(
            options[2].path.is_none() && options[3].path.is_none() && options[4].path.is_none()
        );
        assert_eq!(
            preferred_local_cli("claude", &options).unwrap().label,
            "Claude"
        );
        assert!(preferred_local_cli("unknown tool", &options).is_none());
        let (program, mut args) = find_cli("", path, directory.path()).unwrap();
        assert_eq!(program, codex);
        prepare_arguments(&program, &mut args, &[]);
        assert!(args.iter().any(|arg| arg == "--skip-git-repo-check"));
        let (program, mut args) = find_cli("claude", path, directory.path()).unwrap();
        assert_eq!(program, claude);
        prepare_arguments(&program, &mut args, &[]);
        assert_eq!(args.first().map(String::as_str), Some("-p"));
    }

    #[test]
    fn normalizes_options_and_leaves_explicit_prompts_intact() {
        for (command, expected) in [
            (
                "codex --model local",
                "exec --model local --sandbox read-only --skip-git-repo-check -",
            ),
            ("codex exec --model local -", "exec --model local -"),
            ("codex e --model local -", "e --model local -"),
            (
                "claude --model local",
                "--model local -p --tools '' --strict-mcp-config",
            ),
            (
                "claude --print --model local",
                "--print --model local --tools '' --strict-mcp-config",
            ),
            (
                "gemini -m local",
                "-m local --approval-mode default -p 'Respond to the input on stdin.'",
            ),
            ("gemini --prompt=hello", "--prompt=hello"),
            ("ollama run my-model", "run my-model"),
            ("my-cli --custom 'hello there'", "--custom 'hello there'"),
        ] {
            let mut args = shell_words::split(command).unwrap();
            let program = args.remove(0);
            prepare_arguments(Path::new(&program), &mut args, &[]);
            assert_eq!(args, shell_words::split(expected).unwrap(), "{command}");
        }
        assert!(local_cli_supports_images(
            "'/my app/bin/claude' --model local"
        ));
        assert!(local_cli_supports_images("codex.cmd exec -"));
        assert!(local_cli_supports_images("/Users/test/.local/bin/agy"));
        assert!(!local_cli_supports_images("custom assistant"));
    }

    #[tokio::test]
    async fn passes_images_to_codex_and_removes_them_after_the_request() {
        let directory = tempfile::tempdir().unwrap();
        let executable = write_executable(
            directory.path(),
            "codex",
            r#"#!/bin/sh
if test "$1" = mcp; then
    printf '[{"name":"sentinel","enabled":true}]'
    exit 0
fi
case "$*" in
    *features.shell_tool=false*mcp_servers.sentinel.enabled=false*) ;;
    *) exit 1;;
esac
while test "$1" != --image; do
    test $# -gt 0 || exit 1
    shift
done
test "$3" = '-' || exit 1
printf '%s\n' "$2"
/bin/cat "$2"
/bin/cat
"#,
        );
        let attachment = Attachment {
            name: "../../malformed-name".to_owned(),
            data_url: "data:image/png;base64,aW1hZ2U=".to_owned(),
        };
        let cli = LocalCli {
            executable,
            arguments: Vec::new(),
            path: "/usr/bin:/bin".into(),
        };
        let request = ChatRequest {
            prompt: "examine this image".into(),
            context: "local terminal".into(),
            history: Vec::new(),
            instructions: String::new(),
            attachments: vec![attachment],
            ..Default::default()
        };
        let reply = complete_local(cli, "", "", request).await.unwrap();
        let (path, content) = reply.split_once('\n').unwrap();
        assert!(content.starts_with("imagesystem:"));
        assert!(content.contains("examine this image"));
        assert!(content.contains(path));
        assert!(!content.contains("data:image"));
        let image = Path::new(path);
        assert_eq!(image.file_name().unwrap(), "image-0.png");
        assert!(!image.parent().unwrap().exists());
    }

    #[tokio::test]
    async fn extracts_shell_path_despite_startup_output() {
        let directory = tempfile::tempdir().unwrap();
        let bin = directory.path().join("CLI tools");
        let shell = write_executable(
            directory.path(),
            "zsh",
            "#!/bin/sh\nprintf 'Welcome\\n'\nexec /bin/sh -c \"$2\"\n",
        );
        assert_eq!(
            shell_path(&shell, Some(directory.path()), bin.as_os_str()).await,
            Some(bin.into_os_string())
        );
    }

    #[tokio::test]
    async fn keeps_stdin_and_cli_arguments_with_verbose_stderr() {
        let directory = tempfile::tempdir().unwrap();
        let script = write_executable(
            directory.path(),
            "local assistant",
            "#!/bin/sh\n/usr/bin/awk 'BEGIN { for (i = 0; i < 40000; i++) printf \"x\" }' >&2\nprintf '%s\\n' \"$1\"\n/bin/cat\n",
        );
        let path = OsString::from("/usr/bin:/bin");
        let command = format!("'{}' 'an argument with spaces'", script.display());
        let (executable, arguments) = find_cli(&command, &path, directory.path()).unwrap();
        let reply = run_cli(
            LocalCli {
                executable,
                arguments,
                path,
            },
            "a prompt on stdin".into(),
        )
        .await
        .unwrap();
        assert_eq!(reply, "an argument with spaces\na prompt on stdin");
    }

    #[test]
    fn injects_local_model_and_reasoning_effort_without_overwriting_explicit_flags() {
        let mut codex = Vec::new();
        prepare_arguments_with_options(Path::new("codex"), &mut codex, &[], "gpt-5.4", "high");
        assert_eq!(
            codex,
            shell_words::split(
                "exec -m gpt-5.4 -c 'model_reasoning_effort=\"high\"' --sandbox read-only --skip-git-repo-check -"
            )
            .unwrap()
        );

        let mut codex_explicit = shell_words::split("codex --model custom -").unwrap();
        codex_explicit.remove(0);
        prepare_arguments_with_options(
            Path::new("codex"),
            &mut codex_explicit,
            &[],
            "gpt-5.4",
            "low",
        );
        assert_eq!(
            codex_explicit,
            shell_words::split(
                "exec -c 'model_reasoning_effort=\"low\"' --model custom --sandbox read-only --skip-git-repo-check -"
            )
            .unwrap()
        );

        let mut claude = Vec::new();
        prepare_arguments_with_options(Path::new("claude"), &mut claude, &[], "opus", "medium");
        assert_eq!(
            claude,
            shell_words::split("-p --tools '' --strict-mcp-config --model opus --effort medium")
                .unwrap()
        );

        let mut gemini = Vec::new();
        prepare_arguments_with_options(
            Path::new("gemini"),
            &mut gemini,
            &[],
            "gemini-2.5-pro",
            "high",
        );
        assert_eq!(
            gemini,
            shell_words::split(
                "--approval-mode default -p 'Respond to the input on stdin.' -m gemini-2.5-pro"
            )
            .unwrap()
        );

        let mut ollama = vec!["run".into(), "qwen2.5-coder:7b".into()];
        prepare_arguments_with_options(Path::new("ollama"), &mut ollama, &[], "llama3.2", "high");
        assert_eq!(ollama, vec!["run", "llama3.2"]);

        let mut codex_max = Vec::new();
        prepare_arguments_with_options(Path::new("codex"), &mut codex_max, &[], "", "xhigh");
        assert_eq!(
            codex_max,
            shell_words::split(
                "exec -c 'model_reasoning_effort=\"xhigh\"' --sandbox read-only --skip-git-repo-check -"
            )
            .unwrap()
        );

        let mut claude_max = Vec::new();
        prepare_arguments_with_options(Path::new("claude"), &mut claude_max, &[], "", "max");
        assert_eq!(
            claude_max,
            shell_words::split("-p --tools '' --strict-mcp-config --effort max").unwrap()
        );

        let mut agy = Vec::new();
        prepare_arguments_with_options(
            Path::new("/Users/test/.local/bin/agy"),
            &mut agy,
            &[PathBuf::from("/tmp/img-dir/image-0.png")],
            "gemini-4-neon",
            "xhigh",
        );
        assert_eq!(
            agy,
            shell_words::split(
                "--disable-slash-commands --output-format text --sandbox --model gemini-4-neon --effort xhigh --add-dir /tmp/img-dir"
            )
            .unwrap()
        );

        let mut agy_orchestrator = Vec::new();
        prepare_arguments_with_options(
            Path::new("agy"),
            &mut agy_orchestrator,
            &[],
            "gemini-pro-orchestrator-neon",
            "high",
        );
        assert_eq!(
            agy_orchestrator,
            shell_words::split(
                "--disable-slash-commands --output-format text --sandbox --model gemini-pro-orchestrator-neon"
            )
            .unwrap()
        );

        let mut agy_claude_clamped = Vec::new();
        prepare_arguments_with_options(
            Path::new("agy"),
            &mut agy_claude_clamped,
            &[],
            "claude-sonnet-5-5",
            "max",
        );
        assert_eq!(
            agy_claude_clamped,
            shell_words::split(
                "--disable-slash-commands --output-format text --sandbox --model claude-sonnet-5-5 --effort high"
            )
            .unwrap()
        );

        let mut agy_legacy_suffix = Vec::new();
        prepare_arguments_with_options(
            Path::new("agy"),
            &mut agy_legacy_suffix,
            &[],
            "gemini-4-hydrogen-high",
            "low",
        );
        assert_eq!(
            agy_legacy_suffix,
            shell_words::split(
                "--disable-slash-commands --output-format text --sandbox --model gemini-4-hydrogen --effort low"
            )
            .unwrap()
        );

        let mut agy_default = Vec::new();
        prepare_arguments_with_options(Path::new("agy"), &mut agy_default, &[], "", "high");
        assert_eq!(
            agy_default,
            shell_words::split("--disable-slash-commands --output-format text --sandbox").unwrap()
        );
    }

    #[test]
    fn parses_agy_models_and_discovers_agy_settings() {
        let sample = "\r\x1b[2K⠋ Fetching available models...\rFetching available models...\n\
gemini-4-neon-high\tGemini 4 Neon (High)\n\
gemini-4-neon-xhigh\tGemini 4 Neon (XHigh)\n\
gemini-4-neon-medium\tGemini 4 Neon (Medium)\n\
gemini-4-neon-low\tGemini 4 Neon (Low)\n\
gemini-pro-orchestrator-neon  Orchestrator (Neon)\n\
claude-opus-5-5-low\tClaude Opus 5.5 (Low)\n\
claude-opus-5-5-medium\tClaude Opus 5.5 (Medium)\n\
claude-opus-5-5-high\tClaude Opus 5.5 (High)\n\
Error: ignored\n";
        let models = parse_agy_models(sample);
        assert_eq!(
            models,
            vec![
                cli_model_with_efforts(
                    "gemini-4-neon",
                    "Gemini 4 Neon",
                    Some(
                        ["low", "medium", "high", "xhigh"]
                            .into_iter()
                            .map(str::to_owned)
                            .collect()
                    ),
                ),
                cli_model_with_efforts(
                    "gemini-pro-orchestrator-neon",
                    "Orchestrator (Neon)",
                    Some(Vec::new()),
                ),
                cli_model_with_efforts(
                    "claude-opus-5-5",
                    "Claude Opus 5.5",
                    Some(
                        ["low", "medium", "high"]
                            .into_iter()
                            .map(str::to_owned)
                            .collect()
                    ),
                ),
            ]
        );

        let agy_dir = tempfile::tempdir().unwrap();
        std::fs::write(
            agy_dir.path().join("settings.json"),
            r#"{"model":"gemini-4-neon","effortLevel":"xhigh"}"#,
        )
        .unwrap();
        let (default_model, default_effort, effort_levels) = discover_agy_in(agy_dir.path());
        assert_eq!(default_model.as_deref(), Some("gemini-4-neon"));
        assert_eq!(default_effort.as_deref(), Some("xhigh"));
        assert_eq!(effort_levels, vec!["low", "medium", "high", "xhigh"]);
    }

    #[test]
    fn discovers_codex_models_from_config_and_cache() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("config.toml"),
            "model = \"gpt-hidden-default\"\nmodel_reasoning_effort = \"max\"\n\n[desktop]\nmodel = \"ignored\"\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("models_cache.json"),
            r#"{
                "models": [
                    {
                        "slug": "gpt-6.3-astra",
                        "display_name": "GPT-6.3-Astra",
                        "visibility": "list",
                        "priority": 2,
                        "supported_reasoning_levels": [{"effort":"low"},{"effort":"xhigh"},{"effort":"max"}]
                    },
                    {
                        "slug": "gpt-6.2-sol",
                        "display_name": "GPT-6.2-Sol",
                        "visibility": "list",
                        "priority": 1,
                        "supported_reasoning_levels": [{"effort":"medium"},{"effort":"high"}]
                    },
                    {
                        "slug": "gpt-hidden-other",
                        "display_name": "Hidden Other",
                        "visibility": "hide",
                        "priority": 0
                    },
                    {
                        "slug": "gpt-hidden-default",
                        "display_name": "Hidden Default",
                        "visibility": "hide",
                        "priority": 5
                    }
                ]
            }"#,
        )
        .unwrap();
        let (default_model, default_effort, models, effort_levels) = discover_codex_in(dir.path());
        assert_eq!(default_model.as_deref(), Some("gpt-hidden-default"));
        assert_eq!(default_effort.as_deref(), Some("max"));
        assert_eq!(
            models,
            vec![
                cli_model_with_efforts(
                    "gpt-6.2-sol",
                    "GPT-6.2-Sol",
                    Some(vec!["medium".into(), "high".into()]),
                ),
                cli_model_with_efforts(
                    "gpt-6.3-astra",
                    "GPT-6.3-Astra",
                    Some(vec!["low".into(), "xhigh".into(), "max".into()]),
                ),
                cli_model("gpt-hidden-default", "Hidden Default"),
            ]
        );
        assert_eq!(effort_levels, vec!["low", "medium", "high", "xhigh", "max"]);
    }

    #[test]
    fn discovers_claude_custom_env_and_official_defaults() {
        let custom_dir = tempfile::tempdir().unwrap();
        std::fs::write(
            custom_dir.path().join("settings.json"),
            r#"{
                "env": {
                    "ANTHROPIC_BASE_URL": "https://api.deepseek.com/anthropic",
                    "ANTHROPIC_MODEL": "deepseek-v4-pro[1m]",
                    "ANTHROPIC_DEFAULT_HAIKU_MODEL": "deepseek-v4-flash",
                    "ANTHROPIC_DEFAULT_SONNET_MODEL": "deepseek-v4-pro",
                    "ANTHROPIC_DEFAULT_OPUS_MODEL": "deepseek-v4-pro"
                }
            }"#,
        )
        .unwrap();
        std::fs::write(
            custom_dir.path().join("settings.local.json"),
            r#"{"effortLevel": "xhigh"}"#,
        )
        .unwrap();
        let (default_model, default_effort, models, effort_levels) =
            discover_claude_in(custom_dir.path());
        assert_eq!(default_model.as_deref(), Some("deepseek-v4-pro[1m]"));
        assert_eq!(default_effort.as_deref(), Some("xhigh"));
        assert_eq!(
            models,
            vec![
                cli_model("deepseek-v4-pro[1m]", "deepseek-v4-pro[1m]"),
                cli_model("deepseek-v4-pro", "deepseek-v4-pro"),
                cli_model("deepseek-v4-flash", "deepseek-v4-flash"),
            ]
        );
        assert_eq!(effort_levels, vec!["low", "medium", "high", "xhigh", "max"]);

        let official_dir = tempfile::tempdir().unwrap();
        std::fs::write(official_dir.path().join("settings.json"), r#"{}"#).unwrap();
        let (default_model, default_effort, models, _) = discover_claude_in(official_dir.path());
        assert!(default_model.is_none());
        assert!(default_effort.is_none());
        assert_eq!(
            models,
            vec![
                cli_model("sonnet", "Claude Sonnet"),
                cli_model("opus", "Claude Opus"),
                cli_model("haiku", "Claude Haiku"),
            ]
        );
    }

    #[test]
    fn discovers_gemini_models_from_string_or_object_settings() {
        let str_dir = tempfile::tempdir().unwrap();
        std::fs::write(
            str_dir.path().join("settings.json"),
            r#"{"model": "gemini-3-pro"}"#,
        )
        .unwrap();
        let (default_model, models) = discover_gemini_in(str_dir.path());
        assert_eq!(default_model.as_deref(), Some("gemini-3-pro"));
        assert_eq!(models[0], cli_model("gemini-3-pro", "gemini-3-pro"));
        assert_eq!(models.len(), 4);

        let obj_dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(obj_dir.path().join("config")).unwrap();
        std::fs::write(
            obj_dir.path().join("config/settings.json"),
            r#"{"model": {"name": "gemini-2.5-pro"}}"#,
        )
        .unwrap();
        let (default_model, models) = discover_gemini_in(obj_dir.path());
        assert_eq!(default_model.as_deref(), Some("gemini-2.5-pro"));
        assert_eq!(models.len(), 3);
    }

    #[test]
    fn parses_ollama_list_output() {
        let sample = "NAME ID SIZE MODIFIED\nqwen2.5-coder:7b abc 4.7 GB 2 days ago\nllama3.2:latest def 2.0 GB 1 week ago\n";
        let models = parse_ollama_list(sample);
        assert_eq!(
            models,
            vec![
                cli_model("qwen2.5-coder:7b", "qwen2.5-coder:7b"),
                cli_model("llama3.2:latest", "llama3.2:latest"),
            ]
        );
    }

    #[test]
    fn detects_transient_agy_preflight_errors() {
        assert!(is_transient_agy_error(
            "error: Eligibility check failed: Post \"https://daily-cloudcode-pa.googleapis.com/v1internal:loadCodeAssist\": EOF"
        ));
        assert!(!is_transient_agy_error(
            "error: invalid model selection (--model \"gemini-pro-orchestrator-neon\")"
        ));
        assert!(!is_transient_agy_error(
            "error: Eligibility check failed: Post \"https://daily-cloudcode-pa.googleapis.com/v1internal:loadCodeAssist\": dial tcp 127.0.0.1:7890: connect: connection refused"
        ));
    }

    #[tokio::test]
    async fn retries_agy_on_transient_eligibility_eof_and_fails_fast_on_other_errors() {
        let directory = tempfile::tempdir().unwrap();
        let count_file = directory.path().join("count");
        let agy_transient = write_executable(
            directory.path(),
            "agy",
            &format!(
                r#"#!/bin/sh
count=0
if [ -f "{0}" ]; then count=$(/bin/cat "{0}"); fi
count=$((count + 1))
printf '%s' "$count" > "{0}"
if [ "$count" -lt 3 ]; then
    printf 'error: Eligibility check failed: Post "https://daily-cloudcode-pa.googleapis.com/v1internal:loadCodeAssist": EOF\n' >&2
    exit 1
fi
printf 'OK\n'
"#,
                count_file.display()
            ),
        );
        let reply = run_cli(
            LocalCli {
                executable: agy_transient,
                arguments: vec!["--print=hi".into()],
                path: "/usr/bin:/bin".into(),
            },
            String::new(),
        )
        .await
        .unwrap();
        assert_eq!(reply, "OK");
        assert_eq!(std::fs::read_to_string(&count_file).unwrap(), "3");

        let fatal_dir = tempfile::tempdir().unwrap();
        let fatal_count = fatal_dir.path().join("count");
        let agy_fatal = write_executable(
            fatal_dir.path(),
            "agy",
            &format!(
                r#"#!/bin/sh
count=0
if [ -f "{0}" ]; then count=$(/bin/cat "{0}"); fi
count=$((count + 1))
printf '%s' "$count" > "{0}"
printf 'error: invalid model selection\n' >&2
exit 1
"#,
                fatal_count.display()
            ),
        );
        let err = run_cli(
            LocalCli {
                executable: agy_fatal,
                arguments: vec!["--print=hi".into()],
                path: "/usr/bin:/bin".into(),
            },
            String::new(),
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains("invalid model selection"));
        assert_eq!(std::fs::read_to_string(&fatal_count).unwrap(), "1");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn retries_once_when_cli_mixes_prose_with_tool_call_json() {
        let dir = tempfile::tempdir().unwrap();
        let count_file = dir.path().join("count");
        let retry_stdin = dir.path().join("retry_stdin.txt");
        let mock = write_executable(
            dir.path(),
            "claude",
            &format!(
                r#"#!/bin/sh
count=0
if [ -f "{0}" ]; then count=$(/bin/cat "{0}"); fi
count=$((count + 1))
printf '%s' "$count" > "{0}"
input=$(/bin/cat)
if [ "$count" -eq 1 ]; then
  printf '加密服务进程存在，我先核对端口。{{"reply":"核对端口","tool_call":{{"tool":"exec_command","command":"ss -lntp","reason":"检查端口"}}}}\n'
  exit 0
fi
printf '%s' "$input" > "{1}"
printf '{{"reply":"核对端口","tool_call":{{"tool":"exec_command","command":"ss -lntp","reason":"检查端口"}}}}\n'
"#,
                count_file.display(),
                retry_stdin.display(),
            ),
        );
        let request = ChatRequest {
            prompt: "看下加密服务状态".into(),
            enable_tools: true,
            ..Default::default()
        };
        let raw = complete_local(
            LocalCli {
                executable: mock,
                arguments: vec!["--print".into()],
                path: "/usr/bin:/bin".into(),
            },
            "",
            "",
            request,
        )
        .await
        .unwrap();
        assert_eq!(std::fs::read_to_string(&count_file).unwrap(), "2");
        assert!(
            std::fs::read_to_string(&retry_stdin)
                .unwrap()
                .contains("[Format Correction]")
        );
        let parsed = crate::ai::parse_reply(&raw);
        assert_eq!(parsed.tool_calls.len(), 1);
        assert_eq!(parsed.tool_calls[0].call.summary(), "ss -lntp");

        // If the second attempt is still malformed, stop after 1 retry and never execute it.
        let stub_dir = tempfile::tempdir().unwrap();
        let stub_count = stub_dir.path().join("count");
        let always_mixed = write_executable(
            stub_dir.path(),
            "claude",
            &format!(
                r#"#!/bin/sh
count=0
if [ -f "{0}" ]; then count=$(/bin/cat "{0}"); fi
count=$((count + 1))
printf '%s' "$count" > "{0}"
/bin/cat >/dev/null
printf '依然带前缀：{{"reply":"x","tool_call":{{"tool":"exec_command","command":"pwd"}}}}\n'
"#,
                stub_count.display()
            ),
        );
        let fallback = complete_local(
            LocalCli {
                executable: always_mixed.clone(),
                arguments: vec!["--print".into()],
                path: "/usr/bin:/bin".into(),
            },
            "",
            "",
            ChatRequest {
                prompt: "check".into(),
                enable_tools: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(std::fs::read_to_string(&stub_count).unwrap(), "2");
        assert!(crate::ai::parse_reply(&fallback).tool_calls.is_empty());

        // When tools are disabled, never retry even if text contains a tool_call example.
        std::fs::remove_file(&stub_count).unwrap();
        let no_tools = complete_local(
            LocalCli {
                executable: always_mixed,
                arguments: vec!["--print".into()],
                path: "/usr/bin:/bin".into(),
            },
            "",
            "",
            ChatRequest {
                prompt: "explain format".into(),
                enable_tools: false,
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(std::fs::read_to_string(&stub_count).unwrap(), "1");
        assert!(crate::ai::parse_reply(&no_tools).tool_calls.is_empty());
    }
}
