use kun_proto::CallLogRetentionSettings;
use serde_json::{Map, Value};

use super::{ConfigStore, CoreError, encode_object, lock_config};

impl ConfigStore {
    pub fn load_call_log_retention(&self) -> CallLogRetentionSettings {
        self.read_raw_state_or_default()
            .ok()
            .and_then(|mut state| {
                state
                    .get_mut("settings")?
                    .get_mut("callLogRetention")
                    .map(Value::take)
            })
            .map(CallLogRetentionSettings::from)
            .unwrap_or_default()
    }

    /// Merge only `settings.callLogRetention` with the latest on-disk values.
    /// Never serialize a window's stale or redacted provider/connection snapshot.
    pub fn update_call_log_retention(
        &self,
        edit: impl FnOnce(&mut CallLogRetentionSettings),
    ) -> Result<CallLogRetentionSettings, CoreError> {
        let _lock = lock_config()?;
        let mut state = self.read_raw_state_or_default()?;
        let settings = state
            .entry("settings")
            .or_insert_with(|| Value::Object(Map::new()))
            .as_object_mut()
            .ok_or_else(|| CoreError::Internal("配置中的 settings 必须为对象".into()))?;
        let entry = settings.entry("callLogRetention").or_insert(Value::Null);
        let mut policy = CallLogRetentionSettings::from(entry.clone());
        edit(&mut policy);
        policy = policy.normalized();
        let mut fields = entry.take().as_object().cloned().unwrap_or_default();
        fields.extend(encode_object(policy)?);
        *entry = Value::Object(fields);
        self.write_raw_state(&state)?;
        Ok(policy)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;

    #[test]
    fn legacy_and_malformed_retention_fall_back_to_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("config.json"));
        let defaults = CallLogRetentionSettings::default();
        assert_eq!(store.load_call_log_retention(), defaults);
        for bad in [
            Value::Null,
            json!({}),
            json!(false),
            json!({"retentionDays": 0, "maxFileMb": -1}),
            json!({"retentionDays": "14", "maxFileMb": false}),
        ] {
            let raw = json!({"settings":{"theme":"light","callLogRetention":bad}});
            fs::write(store.path(), raw.to_string()).unwrap();
            let loaded = store.load_readonly();
            assert!(loaded.loaded_from_disk);
            assert_eq!(loaded.state.settings.theme, "light");
            assert_eq!(loaded.state.settings.call_log_retention, defaults);
            assert_eq!(store.load_call_log_retention(), defaults);
        }
    }

    #[test]
    fn updates_preserve_secrets_and_unknown_fields() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("config.json"));
        let raw = json!({
            "settings": {
                "ai": {"openAIAPIKey":"enc:v1:secret"},
                "callLogRetention": {"futureFlag":"keep"},
                "theme":"system"
            },
            "connections":[{"password":"enc:v1:ssh"}],
            "futureData": [1,2,3]
        });
        fs::write(store.path(), raw.to_string()).unwrap();
        let updated = store
            .update_call_log_retention(|policy| {
                policy.retention_days = 14;
                policy.max_file_mb = 32;
            })
            .unwrap();
        assert_eq!(
            updated,
            CallLogRetentionSettings {
                retention_days: 14,
                max_file_mb: 32,
            }
        );
        assert_eq!(store.load_call_log_retention(), updated);
        assert_eq!(
            store.load_readonly().state.settings.call_log_retention,
            updated
        );
        let mut disk: Value = serde_json::from_slice(&fs::read(store.path()).unwrap()).unwrap();
        let entry = &mut disk["settings"]["callLogRetention"];
        assert_eq!(entry["futureFlag"], "keep");
        *entry = raw["settings"]["callLogRetention"].clone();
        assert_eq!(disk, raw);
    }
}
