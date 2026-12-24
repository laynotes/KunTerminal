use kun_proto::AiContextSettings;
use serde_json::{Map, Value};

use super::{ConfigStore, CoreError, encode_object, lock_config};

pub(super) fn edit_context(
    settings: &mut Map<String, Value>,
    edit: impl FnOnce(&mut AiContextSettings),
) -> Result<AiContextSettings, CoreError> {
    let entry = settings.entry("aiContext").or_insert(Value::Null);
    let mut context = AiContextSettings::from(entry.clone());
    edit(&mut context);
    context = context.normalized();
    let mut fields = entry.take().as_object().cloned().unwrap_or_default();
    fields.extend(encode_object(&context)?);
    *entry = Value::Object(fields);
    Ok(context)
}

impl ConfigStore {
    pub fn load_ai_context(&self) -> AiContextSettings {
        self.read_raw_state_or_default()
            .ok()
            .and_then(|mut state| {
                state
                    .get_mut("settings")?
                    .get_mut("aiContext")
                    .map(Value::take)
            })
            .map(AiContextSettings::from)
            .unwrap_or_default()
    }

    /// Change one preference against the latest disk state so unrelated edits
    /// and encrypted credentials from other windows remain untouched.
    pub fn update_ai_context(
        &self,
        edit: impl FnOnce(&mut AiContextSettings),
    ) -> Result<AiContextSettings, CoreError> {
        let _lock = lock_config()?;
        let mut state = self.read_raw_state_or_default()?;
        let settings = state
            .entry("settings")
            .or_insert_with(|| Value::Object(Map::new()))
            .as_object_mut()
            .ok_or_else(|| CoreError::Internal("配置中的 settings 必须为对象".into()))?;
        let context = edit_context(settings, edit)?;
        self.write_raw_state(&state)?;
        Ok(context)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;

    #[test]
    fn context_edits_merge_without_rewriting_secrets_or_other_preferences() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("config.json"));
        let original = json!({
            "settings": {
                "aiContext": {"future": "keep"},
                "ai": {"openAIAPIKey":"enc:v1:preserve"},
                "aiInvestigation": {"maxSteps": 50}
            },
            "connections": [{"password":"enc:v1:ssh"}]
        });
        fs::write(store.path(), original.to_string()).unwrap();
        let second = ConfigStore::at(store.path());
        store.update_ai_context(|s| s.auto_save = false).unwrap();
        second
            .update_ai_context(|s| s.set_model_window("Model-X", Some(96_000)))
            .unwrap();
        store
            .update_ai_context(|s| s.history_turns = Some(12))
            .unwrap();
        let prefs = second.load_ai_context();
        assert_eq!(store.load_readonly().state.settings.ai_context, prefs);
        assert!(!prefs.auto_save);
        assert_eq!(prefs.history_turns, Some(12));
        assert_eq!(prefs.window_override("MODEL-X"), Some(96_000));
        store
            .update_ai_context(|s| *s = AiContextSettings::default())
            .unwrap();
        assert_eq!(second.load_ai_context(), AiContextSettings::default());
        let mut disk: Value = serde_json::from_slice(&fs::read(store.path()).unwrap()).unwrap();
        assert_eq!(disk["settings"]["aiContext"]["future"], "keep");
        disk["settings"]["aiContext"] = original["settings"]["aiContext"].clone();
        assert_eq!(disk, original);
    }
}
