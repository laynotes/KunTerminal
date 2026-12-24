//! Provider credentials stay bound to one provider, endpoint and request header.
//! Editors receive only presence flags and header names.
use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde_json::{Map, Value};
use uuid::Uuid;

use super::{
    AIProviderSettings, AiApiProvider, ConfigStore, CoreError, LegacyConfigState, encode_object,
    lock_config,
};
use crate::ai::normalized_base_url;
use crate::secrets::{decrypt_secret, encrypt_plaintext, encrypt_secret, redact_ai_settings};

const LEGACY_ID: &str = "default-openai";

/// Callers must also match provider IDs. Legacy single-provider settings have
/// no type, so the editor may infer a brand when first materializing the row.
pub fn same_api_endpoint(a: &AiApiProvider, b: &AiApiProvider) -> bool {
    normalized_base_url(&a.base_url) == normalized_base_url(&b.base_url)
        && (a.kind.trim().eq_ignore_ascii_case(b.kind.trim())
            || (a.id == LEGACY_ID && b.id == LEGACY_ID && (a.kind.is_empty() || b.kind.is_empty())))
}

/// Older versions sometimes left the original key in the top-level fields
/// beside a provider list. Never use it as a fallback for a different endpoint.
pub(super) fn migrate_default_api_key(ai: &mut AIProviderSettings) {
    if ai.providers.is_empty() {
        return;
    }
    let key = std::mem::take(&mut ai.openai_api_key);
    ai.has_openai_api_key = false;
    if !key.is_empty()
        && let Some(entry) = ai.providers.iter_mut().find(|entry| entry.id == LEGACY_ID)
        && entry.api_key.is_empty()
        && normalized_base_url(&entry.base_url) == normalized_base_url(&ai.openai_base_url)
    {
        entry.api_key = key;
    }
}

fn has_legacy_api(ai: &AIProviderSettings) -> bool {
    ai.has_openai_api_key
        || !ai.openai_base_url.trim().is_empty()
        || !ai.openai_api_key.trim().is_empty()
        || !ai.openai_model.trim().is_empty()
        || !ai.openai_models.is_empty()
}

fn legacy_entry(ai: &AIProviderSettings) -> Option<AiApiProvider> {
    if !ai.providers.is_empty() || !has_legacy_api(ai) {
        return None;
    }
    let mut models = ai.openai_models.clone();
    let default = ai.openai_model.trim();
    if !default.is_empty() {
        models.retain(|model| model != default);
        models.insert(0, default.to_owned());
    }
    Some(AiApiProvider {
        id: LEGACY_ID.to_owned(),
        name: "OpenAI".to_owned(),
        base_url: normalized_base_url(&ai.openai_base_url).to_owned(),
        api_key: ai.openai_api_key.clone(),
        models,
        multi_modal: ai.openai_multi_modal,
        ..Default::default()
    })
}

fn decrypt_api_key(dir: &Path, value: &str) -> Result<String, CoreError> {
    decrypt_secret(dir, value)
        .map_err(|err| CoreError::Internal(format!("无法读取已保存的 API Key：{err}")))
}

fn unseal(dir: &Path, entry: &mut AiApiProvider) -> Result<(), CoreError> {
    entry.api_key = decrypt_api_key(dir, &entry.api_key)?;
    for value in entry.custom_headers.values_mut() {
        *value = decrypt_secret(dir, value)
            .map_err(|_| CoreError::Internal("无法读取已保存的自定义请求头。".into()))?;
    }
    Ok(())
}

// A new value is always plaintext, even when it starts with "enc:v1:".
// Only a trusted value from the existing file can already be sealed.
fn seal(dir: &Path, fresh: &str, stored: Option<&str>) -> Result<String, CoreError> {
    if fresh.trim().is_empty() {
        encrypt_secret(dir, stored.unwrap_or_default().trim())
    } else {
        encrypt_plaintext(dir, fresh.trim())
    }
    .map_err(|err| CoreError::Internal(format!("无法加密 API Key：{err}")))
}

fn seal_providers(
    dir: &Path,
    ai: &mut AIProviderSettings,
    mut old: AIProviderSettings,
) -> Result<(), CoreError> {
    if ai.providers.is_empty() {
        if !old.providers.is_empty() {
            // Deleting the last provider must not recreate a virtual legacy
            // provider from the previous active model and URL.
            ai.active_provider_id.clear();
            ai.openai_base_url.clear();
            ai.openai_api_key.clear();
            ai.openai_model.clear();
            ai.openai_models.clear();
            ai.openai_multi_modal = false;
            ai.has_openai_api_key = false;
            if ai.mode.eq_ignore_ascii_case("openai") {
                ai.mode = "local".into();
            }
        } else {
            let keep = normalized_base_url(&ai.openai_base_url)
                == normalized_base_url(&old.openai_base_url)
                && (has_legacy_api(ai) || ai.mode.eq_ignore_ascii_case("openai"));
            ai.openai_api_key = seal(dir, &ai.openai_api_key, keep.then_some(&old.openai_api_key))?;
            ai.has_openai_api_key = false;
        }
        return Ok(());
    }

    migrate_default_api_key(&mut old);
    migrate_default_api_key(ai);
    if let Some(legacy) = legacy_entry(&old) {
        old.providers.push(legacy);
    }
    let stored: HashMap<_, _> = old.providers.iter().map(|p| (p.id.as_str(), p)).collect();
    let mut ids = HashSet::new();
    for entry in &mut ai.providers {
        if entry.id.trim().is_empty() {
            entry.id = Uuid::new_v4().to_string();
        }
        if !ids.insert(entry.id.clone()) {
            return Err(CoreError::Validation("提供商标识重复。".into()));
        }
        let previous = stored
            .get(entry.id.as_str())
            .copied()
            .filter(|p| same_api_endpoint(p, entry));
        entry.api_key = seal(dir, &entry.api_key, previous.map(|p| p.api_key.as_str()))?;
        entry.has_api_key = false;
        for (name, value) in &mut entry.custom_headers {
            let saved = previous.and_then(|p| {
                p.custom_headers
                    .iter()
                    .find(|(key, _)| key.eq_ignore_ascii_case(name))
                    .map(|(_, value)| value.as_str())
            });
            if value.trim().is_empty() && saved.is_none_or(|old| old.trim().is_empty()) {
                return Err(CoreError::Validation("请填写自定义请求头的值。".into()));
            }
            *value = seal(dir, value, saved)?;
        }
    }
    Ok(())
}

impl ConfigStore {
    fn read_ai_settings(&self) -> Result<AIProviderSettings, CoreError> {
        let state: LegacyConfigState =
            serde_json::from_value(Value::Object(self.read_raw_state_or_default()?))
                .map_err(|err| CoreError::Internal(format!("读取 AI 配置失败：{err}")))?;
        let mut ai = state.settings.ai;
        migrate_default_api_key(&mut ai);
        Ok(ai)
    }

    pub fn load_ai_provider(&self) -> Result<AIProviderSettings, CoreError> {
        let mut provider = self.read_ai_settings()?;
        if provider.mode.trim().eq_ignore_ascii_case("openai") {
            provider.openai_api_key = decrypt_api_key(self.config_dir(), &provider.openai_api_key)?;
            for entry in &mut provider.providers {
                unseal(self.config_dir(), entry)?;
            }
        } else {
            redact_ai_settings(&mut provider);
        }
        Ok(provider)
    }

    pub fn load_api_provider_by_id(&self, id: &str) -> Result<Option<AiApiProvider>, CoreError> {
        let ai = self.read_ai_settings()?;
        let entry = if id == LEGACY_ID && ai.providers.is_empty() {
            legacy_entry(&ai)
        } else {
            ai.providers.into_iter().find(|entry| entry.id == id)
        };
        let Some(mut entry) = entry else {
            return Ok(None);
        };
        unseal(self.config_dir(), &mut entry)?;
        Ok(Some(entry))
    }

    pub fn save_ai_provider(
        &self,
        provider: AIProviderSettings,
    ) -> Result<AIProviderSettings, CoreError> {
        self.save_ai_provider_with_window(provider, None)
    }

    /// Commit the edited model's optional window and provider in one write.
    /// A missing edit leaves all window overrides alone.
    pub fn save_ai_provider_with_window(
        &self,
        mut provider: AIProviderSettings,
        model_window: Option<(String, Option<u64>)>,
    ) -> Result<AIProviderSettings, CoreError> {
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
        let old = serde_json::from_value(Value::Object(fields.clone()))
            .map_err(|err| CoreError::Internal(format!("读取 AI 配置失败：{err}")))?;
        seal_providers(self.config_dir(), &mut provider, old)?;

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
        if let Some((model, tokens)) = model_window {
            super::ai_context::edit_context(settings, |s| s.set_model_window(&model, tokens))?;
        }
        self.write_raw_state(&state)?;
        redact_ai_settings(&mut provider);
        Ok(provider)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::{ENCRYPTED_SECRET_PREFIX, redact_settings};
    use std::collections::BTreeMap;
    use std::fs;

    fn provider() -> AIProviderSettings {
        AIProviderSettings {
            mode: "openai".into(),
            active_provider_id: "one".into(),
            openai_model: "first".into(),
            openai_base_url: "https://example.test".into(),
            providers: vec![AiApiProvider {
                id: "one".into(),
                kind: "custom".into(),
                base_url: "https://example.test".into(),
                api_key: "example-key".into(),
                custom_headers: BTreeMap::from([
                    ("X-Client".into(), "sensitive-header".into()),
                    ("X-Token".into(), "enc:v1:literal".into()),
                ]),
                timeout_seconds: 81,
                models: vec!["first".into()],
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    #[test]
    fn provider_headers_round_trip_redacted_and_edited() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("config.json"));
        let saved = store.save_ai_provider(provider()).unwrap();
        let disk = fs::read_to_string(store.path()).unwrap();
        for secret in ["example-key", "sensitive-header", "enc:v1:literal"] {
            assert!(!disk.contains(secret));
        }
        let json: Value = serde_json::from_str(&disk).unwrap();
        let entry = &json["settings"]["ai"]["providers"][0];
        assert!(
            entry["customHeaders"]["X-Token"]
                .as_str()
                .unwrap()
                .starts_with(ENCRYPTED_SECRET_PREFIX)
        );
        assert!(entry.get("hasApiKey").is_none());
        assert_eq!(entry["timeoutSeconds"], 81);
        let redacted = store.load_readonly().state.settings;
        assert_eq!(redacted.ai, saved);
        assert_eq!(redact_settings(redacted).ai, saved);
        assert!(saved.providers[0].has_api_key);
        assert!(saved.providers[0].api_key.is_empty());
        assert!(
            saved.providers[0]
                .custom_headers
                .values()
                .all(String::is_empty)
        );

        let mut edit = saved;
        edit.providers[0].name = "Renamed".into();
        edit.providers[0].base_url.push('/');
        edit.providers[0].custom_headers.remove("X-Client");
        edit.providers[0]
            .custom_headers
            .insert("X-New".into(), "header-two".into());
        let mut saved = store.save_ai_provider(edit).unwrap();
        let loaded = store.load_api_provider_by_id("one").unwrap().unwrap();
        assert_eq!(loaded.api_key, "example-key");
        assert_eq!(loaded.custom_headers["X-Token"], "enc:v1:literal");
        assert_eq!(loaded.custom_headers["X-New"], "header-two");
        assert!(!loaded.custom_headers.contains_key("X-Client"));
        assert_eq!(store.load_ai_provider().unwrap().providers[0], loaded);

        saved.mode = "local".into();
        let local = store.save_ai_provider(saved).unwrap();
        assert_eq!(store.load_ai_provider().unwrap(), local);
        assert_eq!(
            store.load_api_provider_by_id("one").unwrap().unwrap(),
            loaded
        );
    }

    #[test]
    fn changed_identity_never_inherits_credentials() {
        for field in ["id", "base", "kind", "header"] {
            let dir = tempfile::tempdir().unwrap();
            let store = ConfigStore::at(dir.path().join("config.json"));
            let mut edit = store.save_ai_provider(provider()).unwrap();
            let entry = &mut edit.providers[0];
            match field {
                "id" => entry.id = "copy".into(),
                "base" => entry.base_url = "https://another.test".into(),
                "kind" => entry.kind = "openai".into(),
                _ => {
                    entry.custom_headers.remove("X-Token");
                    entry
                        .custom_headers
                        .insert("X-Renamed".into(), String::new());
                }
            }
            let before = fs::read(store.path()).unwrap();
            assert!(store.save_ai_provider(edit.clone()).is_err());
            assert_eq!(fs::read(store.path()).unwrap(), before);
            edit.providers[0].custom_headers.clear();
            let saved = store.save_ai_provider(edit).unwrap();
            let loaded = store.load_ai_provider().unwrap();
            assert_eq!(saved.providers[0].has_api_key, field == "header");
            assert_eq!(loaded.providers[0].api_key.is_empty(), field != "header");
            assert!(loaded.providers[0].custom_headers.is_empty());
        }
    }

    #[test]
    fn legacy_defaults_keep_credentials_only_at_the_original_address() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("config.json"));
        let mut legacy = store
            .save_ai_provider(AIProviderSettings {
                mode: "openai".into(),
                openai_api_key: "example-key".into(),
                openai_model: "active".into(),
                openai_models: vec!["other".into(), "active".into()],
                ..Default::default()
            })
            .unwrap();
        let original = store.load_api_provider_by_id(LEGACY_ID).unwrap().unwrap();
        assert_eq!(original.base_url, "https://api.openai.com");
        assert_eq!(original.models, ["active", "other"]);
        legacy.openai_base_url = "https://another.test".into();
        let changed = store.save_ai_provider(legacy).unwrap();
        assert!(!changed.has_openai_api_key);
        assert!(store.load_ai_provider().unwrap().openai_api_key.is_empty());
    }

    #[test]
    fn migrating_and_switching_a_legacy_provider_keeps_only_its_own_key() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("config.json"));
        fs::write(store.path(), r#"{"settings":{"ai":{"mode":"openai","openAIBaseURL":"https://api.deepseek.com","openAIAPIKey":"legacy-key","openAIModel":"chat"}}}"#).unwrap();
        let legacy = store.load_readonly().state.settings.ai;
        assert!(legacy.has_openai_api_key && legacy.openai_api_key.is_empty());
        let mut next = provider();
        next.providers.push(AiApiProvider {
            id: LEGACY_ID.into(),
            kind: "deepseek".into(),
            base_url: legacy.openai_base_url,
            ..Default::default()
        });
        let mut switched = store.save_ai_provider(next).unwrap();
        let actual = store.load_api_provider_by_id(LEGACY_ID).unwrap().unwrap();
        assert_eq!(actual.api_key, "legacy-key");
        assert!(switched.providers[1].has_api_key);
        assert!(!switched.has_openai_api_key);
        assert!(store.load_ai_provider().unwrap().openai_api_key.is_empty());

        switched.providers.pop();
        let mut single = store.save_ai_provider(switched).unwrap();
        assert!(store.load_api_provider_by_id(LEGACY_ID).unwrap().is_none());
        single.providers.clear();
        let empty = store.save_ai_provider(single).unwrap();
        assert!(empty.openai_model.is_empty() && empty.openai_base_url.is_empty());
        assert_eq!(empty.mode, "local");
        assert!(store.load_api_provider_by_id(LEGACY_ID).unwrap().is_none());
    }
}
