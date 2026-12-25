use gpui_kit::{Hsla, rgb};

/// Built-in provider brand marks. The SVGs live under `assets/icons/brands/`
/// and are embedded next to the UI so they render without touching the host
/// asset catalog. Paths follow Simple Icons (CC0 1.0).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Brand {
    #[default]
    Custom,
    OpenAi,
    Anthropic,
    Antigravity,
    Gemini,
    DeepSeek,
    Ollama,
}

impl Brand {
    #[cfg(test)]
    pub(crate) const ALL: [Self; 7] = [
        Self::OpenAi,
        Self::Anthropic,
        Self::Antigravity,
        Self::Gemini,
        Self::DeepSeek,
        Self::Ollama,
        Self::Custom,
    ];

    pub(crate) const PRESETS: [Self; 5] = [
        Self::OpenAi,
        Self::DeepSeek,
        Self::Gemini,
        Self::Ollama,
        Self::Custom,
    ];

    pub(crate) fn kind(self) -> &'static str {
        match self {
            Self::OpenAi => "openai",
            Self::Anthropic => "anthropic",
            Self::Antigravity => "antigravity",
            Self::Gemini => "gemini",
            Self::DeepSeek => "deepseek",
            Self::Ollama => "ollama",
            Self::Custom => "custom",
        }
    }

    pub(crate) fn from_kind(kind: &str) -> Self {
        match kind.trim().to_ascii_lowercase().as_str() {
            "openai" | "open-ai" | "azure" | "azure-openai" | "openai-compatible" => Self::OpenAi,
            "anthropic" | "claude" => Self::Anthropic,
            "antigravity" | "agy" => Self::Antigravity,
            "gemini" | "google" | "googlegemini" | "google-gemini" => Self::Gemini,
            "deepseek" => Self::DeepSeek,
            "ollama" => Self::Ollama,
            _ => Self::Custom,
        }
    }

    pub(crate) fn from_command(command: &str) -> Self {
        let executable = command.split_ascii_whitespace().next().unwrap_or_default();
        let program = executable.rsplit(['/', '\\']).next().unwrap_or(executable);
        let program = program
            .strip_suffix(".exe")
            .unwrap_or(program)
            .to_ascii_lowercase();
        match program.as_str() {
            "codex" | "openai" => Self::OpenAi,
            "claude" | "anthropic" => Self::Anthropic,
            "agy" | "antigravity" => Self::Antigravity,
            "gemini" | "google" => Self::Gemini,
            "deepseek" => Self::DeepSeek,
            "ollama" => Self::Ollama,
            _ => Self::Custom,
        }
    }

    pub(crate) fn from_base_url(base_url: &str) -> Option<Self> {
        let url = base_url.trim().to_ascii_lowercase();
        if url.is_empty() {
            return None;
        }
        if url.contains("deepseek") {
            Some(Self::DeepSeek)
        } else if url.contains("anthropic.com") || url.contains("claude.ai") {
            Some(Self::Anthropic)
        } else if url.contains("googleapis.com") || url.contains("gemini") {
            Some(Self::Gemini)
        } else if url.contains(":11434") || url.contains("ollama") {
            Some(Self::Ollama)
        } else if url.contains("openai.com") || url.contains("openai.azure.com") {
            Some(Self::OpenAi)
        } else {
            None
        }
    }

    pub(crate) fn from_model(model: &str) -> Option<Self> {
        let model = model.trim().to_ascii_lowercase();
        if model.is_empty() {
            return None;
        }
        if model.contains("deepseek") {
            Some(Self::DeepSeek)
        } else if model.contains("claude") {
            Some(Self::Anthropic)
        } else if model.contains("gemini") {
            Some(Self::Gemini)
        } else if model.contains("gpt-")
            || model.contains("chatgpt")
            || model == "o1"
            || model.starts_with("o1-")
            || model == "o3"
            || model.starts_with("o3-")
            || model == "o4"
            || model.starts_with("o4-")
        {
            Some(Self::OpenAi)
        } else {
            None
        }
    }

    fn from_name(name: &str) -> Option<Self> {
        let name = name.trim().to_ascii_lowercase();
        if name.contains("openai") || name.contains("codex") {
            Some(Self::OpenAi)
        } else if name.contains("claude") || name.contains("anthropic") {
            Some(Self::Anthropic)
        } else if name.contains("antigravity") {
            Some(Self::Antigravity)
        } else if name.contains("gemini") || name.contains("google") {
            Some(Self::Gemini)
        } else if name.contains("deepseek") {
            Some(Self::DeepSeek)
        } else if name.contains("ollama") {
            Some(Self::Ollama)
        } else {
            None
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn from_provider(kind: &str, name: &str) -> Self {
        let brand = Self::from_kind(kind);
        if brand != Self::Custom {
            return brand;
        }
        Self::from_name(name).unwrap_or(Self::Custom)
    }

    pub(crate) fn from_api_provider(
        kind: &str,
        name: &str,
        base_url: &str,
        models: &[String],
    ) -> Self {
        let kind_norm = kind.trim().to_ascii_lowercase();
        if kind_norm == "custom" {
            return Self::Custom;
        }
        let kind_brand = Self::from_kind(&kind_norm);
        if !matches!(kind_brand, Self::Custom | Self::OpenAi) {
            return kind_brand;
        }
        if let Some(brand) = Self::from_base_url(base_url) {
            return brand;
        }
        let has_base_url = !base_url.trim().is_empty();
        let generic_openai_name = name.trim().eq_ignore_ascii_case("openai");
        if !(has_base_url && generic_openai_name)
            && let Some(brand) = Self::from_name(name)
        {
            return brand;
        }
        if let Some(brand) = models.iter().find_map(|model| Self::from_model(model)) {
            return brand;
        }
        if let Some(brand) = Self::from_name(name) {
            return brand;
        }
        if matches!(
            kind_norm.as_str(),
            "openai" | "openai-compatible" | "azure" | "azure-openai" | "open-ai"
        ) && !has_base_url
        {
            Self::OpenAi
        } else {
            Self::Custom
        }
    }

    pub(crate) fn svg(self) -> &'static [u8] {
        match self {
            Self::OpenAi => include_bytes!("../assets/icons/brands/openai.svg"),
            Self::Anthropic => include_bytes!("../assets/icons/brands/claude.svg"),
            Self::Antigravity => include_bytes!("../assets/icons/brands/antigravity.svg"),
            Self::Gemini => include_bytes!("../assets/icons/brands/gemini.svg"),
            Self::DeepSeek => include_bytes!("../assets/icons/brands/deepseek.svg"),
            Self::Ollama => include_bytes!("../assets/icons/brands/ollama.svg"),
            Self::Custom => include_bytes!("../assets/icons/brands/custom.svg"),
        }
    }

    /// Brand accents that remain legible on both the light and dark surfaces.
    /// `None` lets the caller's foreground color tint the mark.
    pub(crate) fn tint(self) -> Option<Hsla> {
        match self {
            Self::Anthropic => Some(rgb(0xd97757).into()),
            Self::Antigravity => Some(rgb(0x3186ff).into()),
            Self::Gemini => Some(rgb(0x4285f4).into()),
            Self::DeepSeek => Some(rgb(0x4d6bfe).into()),
            Self::OpenAi | Self::Ollama | Self::Custom => None,
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::OpenAi => "OpenAI",
            Self::Anthropic => "Anthropic",
            Self::Antigravity => "Antigravity",
            Self::Gemini => "Gemini",
            Self::DeepSeek => "DeepSeek",
            Self::Ollama => "Ollama",
            Self::Custom => "自定义",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_provider_kinds_and_commands_to_brand_marks() {
        assert_eq!(Brand::from_kind("DeepSeek"), Brand::DeepSeek);
        assert_eq!(Brand::from_kind("googlegemini"), Brand::Gemini);
        assert_eq!(Brand::from_kind("antigravity"), Brand::Antigravity);
        assert_eq!(Brand::from_command("/opt/bin/codex --fast"), Brand::OpenAi);
        assert_eq!(Brand::from_command("claude"), Brand::Anthropic);
        assert_eq!(
            Brand::from_command("/Users/test/.local/bin/agy"),
            Brand::Antigravity
        );
        assert_eq!(Brand::from_command("gemini"), Brand::Gemini);
        assert_eq!(Brand::from_command("ollama run x"), Brand::Ollama);
        assert_eq!(Brand::from_command("my-cli"), Brand::Custom);
        assert_eq!(Brand::from_provider("custom", "DeepSeek"), Brand::DeepSeek);
        assert_eq!(Brand::from_provider("openai", "Anything"), Brand::OpenAi);
        assert_eq!(
            Brand::from_base_url("https://api.deepseek.com"),
            Some(Brand::DeepSeek)
        );
        assert_eq!(
            Brand::from_base_url("https://api.anthropic.com"),
            Some(Brand::Anthropic)
        );
        assert_eq!(
            Brand::from_base_url("https://generativelanguage.googleapis.com/v1beta/openai"),
            Some(Brand::Gemini)
        );
        assert_eq!(
            Brand::from_base_url("http://localhost:11434/v1"),
            Some(Brand::Ollama)
        );
        assert_eq!(
            Brand::from_model("deepseek-v4-flash"),
            Some(Brand::DeepSeek)
        );
        assert_eq!(
            Brand::from_model("claude-sonnet-4-6"),
            Some(Brand::Anthropic)
        );
        assert_eq!(Brand::from_model("gemini-2.5-pro"), Some(Brand::Gemini));
        assert_eq!(Brand::from_model("o4-mini"), Some(Brand::OpenAi));
        assert_eq!(
            Brand::from_api_provider(
                "openai",
                "OpenAI",
                "https://api.deepseek.com",
                &["deepseek-v4-flash".into()],
            ),
            Brand::DeepSeek
        );
        assert_eq!(
            Brand::from_api_provider(
                "openai",
                "OpenAI",
                "https://proxy.example.com/v1",
                &["deepseek-chat".into()],
            ),
            Brand::DeepSeek
        );
        assert_eq!(
            Brand::from_api_provider(
                "openai",
                "My Proxy",
                "https://proxy.example.com/v1",
                &["llama-3.3-70b".into()],
            ),
            Brand::Custom
        );
        assert_eq!(
            Brand::from_api_provider(
                "custom",
                "workbuddy",
                "http://127.0.0.1:18888/v1",
                &["deepseek-v4.1-flash".into(), "kimi-k3.2-flash".into()],
            ),
            Brand::Custom
        );
        assert_eq!(
            Brand::from_api_provider(
                "custom",
                "DeepSeek Proxy",
                "https://api.deepseek.com",
                &["deepseek-chat".into()],
            ),
            Brand::Custom
        );
    }

    #[test]
    fn every_brand_embeds_valid_svg_markup() {
        for brand in Brand::ALL {
            let svg = std::str::from_utf8(brand.svg()).expect("brand SVG is UTF-8");
            assert!(svg.contains("<svg"), "{brand:?}");
            assert!(svg.contains("viewBox=\"0 0 24 24\""), "{brand:?}");
            assert!(svg.contains("width=\"24\" height=\"24\""), "{brand:?}");
        }
    }
}
