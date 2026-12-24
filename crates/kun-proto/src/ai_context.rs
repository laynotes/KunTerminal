//! Desktop conversation retention and model input limits. Missing or invalid
//! individual fields do not invalidate unrelated settings in older profiles.
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "Value", rename_all = "camelCase")]
pub struct AiContextSettings {
    pub auto_save: bool,
    pub restore_last: bool,
    pub history_limit: usize,
    pub window_tokens: Option<u64>,
    pub tool_budget_chars: Option<usize>,
    pub history_turns: Option<usize>,
    pub auto_compact: bool,
    pub compact_percent: u8,
    pub preserve_outputs: bool,
    pub terminal_lines: usize,
    pub model_windows: BTreeMap<String, u64>,
}

impl Default for AiContextSettings {
    fn default() -> Self {
        Self {
            auto_save: true,
            restore_last: true,
            history_limit: 100,
            window_tokens: None,
            tool_budget_chars: None,
            history_turns: None,
            auto_compact: true,
            compact_percent: 80,
            preserve_outputs: true,
            terminal_lines: 120,
            model_windows: BTreeMap::new(),
        }
    }
}

impl AiContextSettings {
    pub const WINDOW: std::ops::RangeInclusive<u64> = 1_024..=10_000_000;
    pub const TOOL_BUDGET: std::ops::RangeInclusive<usize> = 1_000..=1_000_000;
    pub const HISTORY: std::ops::RangeInclusive<usize> = 1..=1_000;
    pub const TERMINAL_LINES: std::ops::RangeInclusive<usize> = 1..=1_000;
    pub const COMPACT_PERCENT: std::ops::RangeInclusive<u8> = 10..=100;

    /// Explicit override only, for editing a model without copying the global default.
    pub fn model_window(&self, model: &str) -> Option<u64> {
        let key = model.trim().to_lowercase();
        if key.is_empty() {
            return None;
        }
        self.model_windows
            .get(&key)
            .or_else(|| {
                self.model_windows
                    .iter()
                    .find(|(name, _)| name.trim().to_lowercase() == key)
                    .map(|(_, value)| value)
            })
            .copied()
            .filter(|n| Self::WINDOW.contains(n))
    }

    pub fn window_override(&self, model: &str) -> Option<u64> {
        self.model_window(model).or(self.window_tokens)
    }

    pub fn set_model_window(&mut self, model: &str, tokens: Option<u64>) {
        let key = model.trim().to_lowercase();
        if key.is_empty() {
            return;
        }
        self.model_windows
            .retain(|name, _| name.trim().to_lowercase() != key);
        if let Some(tokens) = tokens.filter(|n| Self::WINDOW.contains(n)) {
            self.model_windows.insert(key, tokens);
        }
    }

    pub fn normalized(mut self) -> Self {
        let defaults = Self::default();
        self.window_tokens = self.window_tokens.filter(|n| Self::WINDOW.contains(n));
        self.tool_budget_chars = self
            .tool_budget_chars
            .filter(|n| Self::TOOL_BUDGET.contains(n));
        self.history_turns = self.history_turns.filter(|n| Self::HISTORY.contains(n));
        if !Self::HISTORY.contains(&self.history_limit) {
            self.history_limit = defaults.history_limit;
        }
        if !Self::COMPACT_PERCENT.contains(&self.compact_percent) {
            self.compact_percent = defaults.compact_percent;
        }
        if !Self::TERMINAL_LINES.contains(&self.terminal_lines) {
            self.terminal_lines = defaults.terminal_lines;
        }
        self.model_windows = self
            .model_windows
            .into_iter()
            .filter(|(model, tokens)| !model.trim().is_empty() && Self::WINDOW.contains(tokens))
            .map(|(model, tokens)| (model.trim().to_lowercase(), tokens))
            .collect();
        self
    }
}

impl From<Value> for AiContextSettings {
    fn from(value: Value) -> Self {
        let defaults = Self::default();
        let flag = |key: &str, fallback| value[key].as_bool().unwrap_or(fallback);
        let count = |key: &str| value[key].as_u64().and_then(|n| usize::try_from(n).ok());
        Self {
            auto_save: flag("autoSave", defaults.auto_save),
            restore_last: flag("restoreLast", defaults.restore_last),
            history_limit: count("historyLimit").unwrap_or(defaults.history_limit),
            window_tokens: value["windowTokens"].as_u64(),
            tool_budget_chars: count("toolBudgetChars"),
            history_turns: count("historyTurns"),
            auto_compact: flag("autoCompact", defaults.auto_compact),
            compact_percent: count("compactPercent")
                .and_then(|n| u8::try_from(n).ok())
                .unwrap_or(defaults.compact_percent),
            preserve_outputs: flag("preserveOutputs", defaults.preserve_outputs),
            terminal_lines: count("terminalLines").unwrap_or(defaults.terminal_lines),
            model_windows: value["modelWindows"]
                .as_object()
                .into_iter()
                .flatten()
                .filter_map(|(model, limit)| Some((model.clone(), limit.as_u64()?)))
                .collect(),
        }
        .normalized()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn model_specific_then_global_then_automatic() {
        let mut settings = AiContextSettings::default();
        assert_eq!(settings.window_override("any"), None);
        settings.window_tokens = Some(64_000);
        settings.model_windows.insert("Model-A".into(), 128_000);
        assert_eq!(settings.window_override(" model-a "), Some(128_000));
        assert_eq!(settings.window_override("MODEL-B"), Some(64_000));
        settings.set_model_window("model-A", Some(200_000));
        assert_eq!(settings.model_windows.len(), 1);
        assert_eq!(settings.window_override("MODEL-A"), Some(200_000));
        settings.set_model_window("Model-a", None);
        assert_eq!(settings.window_override("model-a"), Some(64_000));
    }

    #[test]
    fn old_or_malformed_settings_keep_valid_choices() {
        let old: crate::Settings = serde_json::from_value(json!({})).unwrap();
        assert_eq!(old.ai_context, AiContextSettings::default());
        let loaded: crate::Settings = serde_json::from_value(json!({
            "aiContext": {
                "autoSave": false, "historyLimit": 0, "windowTokens": 999,
                "modelWindows": {"A": 8192, "b": false, "c": -1, " ": 2048},
                "compactPercent": 999, "historyTurns": null, "terminalLines": 1200,
                "toolBudgetChars": 25000, "preserveOutputs": "yes"
            }
        }))
        .unwrap();
        assert_eq!(
            loaded.ai_context,
            AiContextSettings {
                auto_save: false,
                tool_budget_chars: Some(25000),
                model_windows: BTreeMap::from([("a".into(), 8192)]),
                ..Default::default()
            }
        );
    }
}
