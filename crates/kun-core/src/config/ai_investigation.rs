use kun_proto::AiInvestigationSettings;
use serde_json::{Map, Value};

use super::{ConfigStore, CoreError, encode_object, lock_config};

impl ConfigStore {
    pub fn load_ai_investigation(&self) -> AiInvestigationSettings {
        self.read_raw_state_or_default()
            .ok()
            .and_then(|mut state| {
                state
                    .get_mut("settings")?
                    .get_mut("aiInvestigation")
                    .map(Value::take)
            })
            .map(AiInvestigationSettings::from)
            .unwrap_or_default()
    }

    /// Merge just the edited preference with the latest on-disk values. Never
    /// serialize a window's stale or redacted provider/connection snapshot.
    pub fn update_ai_investigation(
        &self,
        edit: impl FnOnce(&mut AiInvestigationSettings),
    ) -> Result<AiInvestigationSettings, CoreError> {
        let _lock = lock_config()?;
        let mut state = self.read_raw_state_or_default()?;
        let settings = state
            .entry("settings")
            .or_insert_with(|| Value::Object(Map::new()))
            .as_object_mut()
            .ok_or_else(|| CoreError::Internal("配置中的 settings 必须为对象".into()))?;
        let entry = settings.entry("aiInvestigation").or_insert(Value::Null);
        let mut limits = AiInvestigationSettings::from(entry.clone());
        edit(&mut limits);
        limits = limits.normalized();
        let mut fields = entry.take().as_object().cloned().unwrap_or_default();
        fields.extend(encode_object(limits)?);
        *entry = Value::Object(fields);
        self.write_raw_state(&state)?;
        Ok(limits)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;

    #[test]
    fn legacy_and_malformed_limits_do_not_disable_guards_or_break_loading() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("config.json"));
        let defaults = AiInvestigationSettings::default();
        assert_eq!(store.load_ai_investigation(), defaults);
        for bad in [
            Value::Null,
            json!({}),
            json!(false),
            json!({"maxSteps":null}),
            json!({"maxSteps":0,"continuationSteps":15,"failureLimit":4,"detectRepeats":0}),
            json!({"maxSteps":-2}),
            json!({"maxSteps":"40"}),
            json!({"maxSteps":false}),
        ] {
            let raw = json!({"settings":{"theme":"light","aiInvestigation":bad}});
            fs::write(store.path(), raw.to_string()).unwrap();
            let loaded = store.load_readonly();
            assert!(loaded.loaded_from_disk);
            assert_eq!(loaded.state.settings.theme, "light");
            assert_eq!(loaded.state.settings.ai_investigation, defaults);
            assert_eq!(store.load_ai_investigation(), defaults);
        }
    }

    #[test]
    fn windows_edit_independently_without_rewriting_secrets_or_unknown_fields() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("config.json"));
        let raw = json!({
            "settings": {
                "ai": {"openAIAPIKey":"enc:v1:secret","providers":[{"apiKey":"enc:v1:key","customHeaders":{"X-Key":"enc:v1:header"}}]},
                "aiInvestigation": {"futureFlag":"keep"},
                "theme":"system", "futureSettings":true
            },
            "connections":[{"password":"enc:v1:ssh"}],
            "futureData": [1,2,3]
        });
        fs::write(store.path(), raw.to_string()).unwrap();
        let other = ConfigStore::at(store.path());
        store
            .update_ai_investigation(|s| s.max_steps = None)
            .unwrap();
        assert_eq!(other.load_ai_investigation().max_steps, None);
        other
            .update_ai_investigation(|s| s.detect_repeats = false)
            .unwrap();
        store
            .update_ai_investigation(|s| s.max_steps = Some(71))
            .unwrap();
        let expected = AiInvestigationSettings {
            max_steps: Some(71),
            detect_repeats: false,
            ..Default::default()
        };
        assert_eq!(other.load_ai_investigation(), expected);
        assert_eq!(
            store.load_readonly().state.settings.ai_investigation,
            expected
        );
        let mut disk: Value = serde_json::from_slice(&fs::read(store.path()).unwrap()).unwrap();
        let entry = &mut disk["settings"]["aiInvestigation"];
        assert_eq!(entry["futureFlag"], "keep");
        *entry = raw["settings"]["aiInvestigation"].clone();
        assert_eq!(disk, raw);
    }
}
