//! The request builder and context indicator share the same context window,
//! history limits and token estimator. Provider counts describe an earlier call.
use kun_core::ai::{ChatRequest, Message, tools::openai_tool_definitions};
use kun_proto::AiContextSettings;
use std::sync::LazyLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowSource {
    Override,
    Model,
    Estimate,
}

#[derive(Clone, Copy, Debug)]
pub struct Budget {
    pub window: u64,
    pub source: WindowSource,
    pub tool_chars: usize,
    pub history_turns: usize,
}

impl Budget {
    pub fn new(model: &str, settings: &AiContextSettings) -> Self {
        let (window, source) = match settings.window_override(model) {
            Some(window) if AiContextSettings::WINDOW.contains(&window) => {
                (window, WindowSource::Override)
            }
            _ => model_window(model),
        };
        // Scale from the previous 24k characters and six turns at 128k.
        // Even a very large advertised context should not send an entire archive.
        let tool_chars = settings
            .tool_budget_chars
            .filter(|n| AiContextSettings::TOOL_BUDGET.contains(n))
            .unwrap_or_else(|| (window as usize * 3 / 16).clamp(1_000, 256_000));
        let history_turns = settings
            .history_turns
            .filter(|n| AiContextSettings::HISTORY.contains(n))
            .unwrap_or_else(|| (window as usize * 6 / 128_000).clamp(1, 64));
        Self {
            window,
            source,
            tool_chars,
            history_turns,
        }
    }

    pub fn threshold(self, settings: &AiContextSettings) -> u64 {
        (self.window * u64::from(settings.compact_percent.clamp(10, 100))).div_ceil(100)
    }
}

fn model_window(model: &str) -> (u64, WindowSource) {
    use WindowSource::{Estimate, Model};
    let lower = model.trim().to_ascii_lowercase();
    let id = lower.rsplit('/').next().unwrap_or_default();
    let matches = |base: &str| {
        id.strip_prefix(base)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(['-', ':', '[', '@']))
    };
    if id.ends_with("[1m]")
        || [
            "deepseek-v4-flash",
            "deepseek-v4-pro",
            "deepseek-v4.1",
            "deepseek-flash",
            "deepseek-pro",
            "claude-opus-4-6",
            "claude-opus-4-7",
            "claude-opus-4-8",
            "claude-sonnet-4-6",
            "claude-opus-5",
            "claude-sonnet-5",
            "claude-fable-5",
            "claude-haiku-5",
        ]
        .into_iter()
        .any(matches)
    {
        (1_000_000, Model)
    } else if matches("gpt-5.4-mini") || matches("gpt-5.4-nano") {
        (400_000, Model)
    } else if matches("gpt-5.4") || matches("gpt-5.5") {
        (1_050_000, Model)
    } else if matches("gpt-4.1") || matches("gpt-4-1") {
        (1_047_576, Model)
    } else if matches("gemini-2.5-pro") || matches("gemini-2.5-flash") {
        (1_048_576, Model)
    } else if id.starts_with("gemini") {
        (1_000_000, Estimate)
    } else if id.starts_with("gpt-5") {
        (400_000, Estimate)
    } else if ["claude", "sonnet", "opus", "haiku", "o1", "o3", "o4"]
        .iter()
        .any(|p| id.starts_with(*p))
    {
        (200_000, Estimate)
    } else {
        (128_000, Estimate)
    }
}

pub fn text_tokens(text: &str) -> u64 {
    // An estimate only: model-specific tokenizers are not shipped with the UI.
    let mut weight = 0u64;
    for ch in text.chars() {
        weight += if ch.is_ascii() { 34u64 } else { 115 };
    }
    weight.div_ceil(100)
}

// Estimate schema overhead once. The local CLI and individual API providers
// may serialize their schemas and image attachments differently.
static TOOL_TOKENS: LazyLock<[[u64; 2]; 2]> = LazyLock::new(|| {
    [false, true].map(|ssh| {
        [false, true].map(|elevated| {
            let defs = openai_tool_definitions(elevated, ssh);
            text_tokens(&serde_json::to_string(&defs).unwrap_or_default())
        })
    })
});

pub fn message_tokens(message: &Message) -> u64 {
    let envelope = match (&*message.role, message.native_call.is_some()) {
        ("tool", true) => 70,
        ("tool", false) => 14,
        _ => 5,
    };
    text_tokens(&message.content) + envelope
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Costs {
    pub system: u64,
    pub chat: u64,
    pub tools: u64,
    pub environment: u64,
}

impl Costs {
    pub fn total(&self) -> u64 {
        self.system + self.chat + self.tools + self.environment
    }

    pub fn for_request(request: &ChatRequest) -> Self {
        Self::new(
            text_tokens(&request.instructions),
            request.enable_tools,
            request.has_ssh_connection,
            request.allow_privilege_escalation,
            &request.prompt,
            request.attachments.len(),
            text_tokens(&request.context),
        )
    }

    pub fn new(
        instructions: u64,
        tools: bool,
        ssh: bool,
        elevated: bool,
        prompt: &str,
        images: usize,
        environment: u64,
    ) -> Self {
        let overhead = if tools {
            120 + TOOL_TOKENS[ssh as usize][elevated as usize]
        } else {
            80
        };
        Self {
            system: instructions + overhead,
            chat: text_tokens(prompt) + images as u64 * 1_024,
            tools: 0,
            environment,
        }
    }

    pub fn with_history(mut self, history: &[Message]) -> Self {
        for item in history {
            if item.role == "tool" {
                self.tools += message_tokens(item);
            } else {
                self.chat += message_tokens(item);
            }
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_and_global_overrides_win_over_detected_window() {
        let mut settings = AiContextSettings::default();
        let fallback = Budget::new("private-deployment", &settings);
        assert_eq!(fallback.source, WindowSource::Estimate);
        assert_eq!(
            (fallback.window, fallback.tool_chars, fallback.history_turns),
            (128_000, 24_000, 6)
        );
        for name in [
            "DeepSeek-V4-Flash",
            "api/deepseek-v4-pro[1m]",
            "deepseek-v4.1",
            "deepseek-flash",
            "deepseek-pro",
        ] {
            let budget = Budget::new(name, &settings);
            assert_eq!(budget.window, 1_000_000);
            assert!(budget.history_turns > fallback.history_turns);
            assert!(budget.tool_chars > fallback.tool_chars);
        }
        assert_eq!(Budget::new("gpt-5.4", &settings).window, 1_050_000);
        assert_eq!(Budget::new("gpt-5.4-mini", &settings).window, 400_000);
        settings.window_tokens = Some(32_000);
        settings.set_model_window("deepseek-v4-flash", Some(64_000));
        assert_eq!(Budget::new("other", &settings).window, 32_000);
        let budget = Budget::new("DeepSeek-V4-Flash", &settings);
        assert_eq!(budget.source, WindowSource::Override);
        assert_eq!(
            (budget.window, budget.tool_chars, budget.history_turns),
            (64_000, 12_000, 3)
        );
        assert_eq!(budget.threshold(&settings), 51_200);
    }
}
