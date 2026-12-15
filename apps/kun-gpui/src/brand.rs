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
    Gemini,
    DeepSeek,
    Ollama,
}

impl Brand {
    pub(crate) const PRESETS: [Self; 5] = [
        Self::OpenAi,
        Self::DeepSeek,
        Self::Gemini,
        Self::Ollama,
        Self::Custom,
    ];

    pub(crate) fn from_kind(kind: &str) -> Self {
        match kind.trim().to_ascii_lowercase().as_str() {
            "openai" | "open-ai" | "azure" | "azure-openai" | "openai-compatible" => Self::OpenAi,
            "anthropic" | "claude" => Self::Anthropic,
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
            "gemini" | "google" => Self::Gemini,
            "deepseek" => Self::DeepSeek,
            "ollama" => Self::Ollama,
            _ => Self::Custom,
        }
    }

    pub(crate) fn from_provider(kind: &str, name: &str) -> Self {
        let brand = Self::from_kind(kind);
        if brand != Self::Custom {
            return brand;
        }
        let name = name.trim().to_ascii_lowercase();
        if name.contains("openai") || name.contains("codex") {
            Self::OpenAi
        } else if name.contains("claude") || name.contains("anthropic") {
            Self::Anthropic
        } else if name.contains("gemini") || name.contains("google") {
            Self::Gemini
        } else if name.contains("deepseek") {
            Self::DeepSeek
        } else if name.contains("ollama") {
            Self::Ollama
        } else {
            Self::Custom
        }
    }

    pub(crate) fn svg(self) -> &'static [u8] {
        match self {
            Self::OpenAi => include_bytes!("../assets/icons/brands/openai.svg"),
            Self::Anthropic => include_bytes!("../assets/icons/brands/anthropic.svg"),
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
            Self::Anthropic => Some(rgb(0xe0785d).into()),
            Self::Gemini => Some(rgb(0x5b8def).into()),
            Self::DeepSeek => Some(rgb(0x6c8cff).into()),
            Self::OpenAi | Self::Ollama | Self::Custom => None,
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::OpenAi => "OpenAI",
            Self::Anthropic => "Anthropic",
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
        assert_eq!(Brand::from_command("/opt/bin/codex --fast"), Brand::OpenAi);
        assert_eq!(Brand::from_command("claude"), Brand::Anthropic);
        assert_eq!(Brand::from_command("gemini"), Brand::Gemini);
        assert_eq!(Brand::from_command("ollama run x"), Brand::Ollama);
        assert_eq!(Brand::from_command("my-cli"), Brand::Custom);
        assert_eq!(Brand::from_provider("custom", "DeepSeek"), Brand::DeepSeek);
        assert_eq!(Brand::from_provider("openai", "Anything"), Brand::OpenAi);
    }

    #[test]
    fn every_brand_embeds_valid_svg_markup() {
        for brand in Brand::PRESETS {
            let svg = std::str::from_utf8(brand.svg()).expect("brand SVG is UTF-8");
            assert!(svg.contains("<svg"), "{brand:?}");
            assert!(svg.contains("viewBox=\"0 0 24 24\""), "{brand:?}");
        }
    }
}
