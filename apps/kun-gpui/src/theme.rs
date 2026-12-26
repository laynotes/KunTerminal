mod skins;

use gpui_kit::{Hsla, WindowAppearance, rgb, rgba};
use kun_terminal::{TerminalPalette, TerminalRgb};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeMode {
    Dark,
    Light,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppearanceMode {
    Light,
    Dark,
    System,
}

impl AppearanceMode {
    pub fn from_str_or_dark(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "light" => Self::Light,
            "system" => Self::System,
            _ => Self::Dark,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Dark => "dark",
            Self::System => "system",
        }
    }

    pub fn resolve(self, window_appearance: WindowAppearance) -> ThemeMode {
        match self {
            Self::Light => ThemeMode::Light,
            Self::Dark => ThemeMode::Dark,
            Self::System => match window_appearance {
                WindowAppearance::Light | WindowAppearance::VibrantLight => ThemeMode::Light,
                WindowAppearance::Dark | WindowAppearance::VibrantDark => ThemeMode::Dark,
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeSkin {
    Paper,
    SolarizedLight,
    AyuLight,
    GitHubLight,
    CatppuccinLatte,
    RosePineDawn,
    EverforestLight,
    Graphite,
    TokyoNight,
    Dracula,
    CatppuccinMocha,
    Nord,
    GruvboxDark,
    RosePine,
    Kanagawa,
    EverforestDark,
}

impl From<ThemeMode> for ThemeSkin {
    fn from(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Light => Self::Paper,
            ThemeMode::Dark => Self::Graphite,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct SkinPreview {
    pub sidebar: Hsla,
    pub canvas: Hsla,
    pub line: Hsla,
    pub primary: Hsla,
    pub selection: Hsla,
    pub text: Hsla,
    pub muted: Hsla,
    pub dots: [Hsla; 3],
}

impl ThemeSkin {
    pub const LIGHT: [Self; 7] = [
        Self::Paper,
        Self::SolarizedLight,
        Self::AyuLight,
        Self::GitHubLight,
        Self::CatppuccinLatte,
        Self::RosePineDawn,
        Self::EverforestLight,
    ];

    pub const DARK: [Self; 9] = [
        Self::Graphite,
        Self::TokyoNight,
        Self::Dracula,
        Self::CatppuccinMocha,
        Self::Nord,
        Self::GruvboxDark,
        Self::RosePine,
        Self::Kanagawa,
        Self::EverforestDark,
    ];

    pub const ALL: [Self; 16] = [
        Self::Paper,
        Self::SolarizedLight,
        Self::AyuLight,
        Self::GitHubLight,
        Self::CatppuccinLatte,
        Self::RosePineDawn,
        Self::EverforestLight,
        Self::Graphite,
        Self::TokyoNight,
        Self::Dracula,
        Self::CatppuccinMocha,
        Self::Nord,
        Self::GruvboxDark,
        Self::RosePine,
        Self::Kanagawa,
        Self::EverforestDark,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            Self::Paper => "paper",
            Self::SolarizedLight => "solarized-light",
            Self::AyuLight => "ayu-light",
            Self::GitHubLight => "github-light",
            Self::CatppuccinLatte => "catppuccin-latte",
            Self::RosePineDawn => "rose-pine-dawn",
            Self::EverforestLight => "everforest-light",
            Self::Graphite => "graphite",
            Self::TokyoNight => "tokyo-night",
            Self::Dracula => "dracula",
            Self::CatppuccinMocha => "catppuccin-mocha",
            Self::Nord => "nord",
            Self::GruvboxDark => "gruvbox-dark",
            Self::RosePine => "rose-pine",
            Self::Kanagawa => "kanagawa",
            Self::EverforestDark => "everforest-dark",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Paper => "纸白",
            Self::SolarizedLight => "Solarized",
            Self::AyuLight => "Ayu",
            Self::GitHubLight => "GitHub",
            Self::CatppuccinLatte => "Catppuccin Latte",
            Self::RosePineDawn => "Rosé Pine Dawn",
            Self::EverforestLight => "Everforest",
            Self::Graphite => "石墨",
            Self::TokyoNight => "Tokyo Night",
            Self::Dracula => "Dracula",
            Self::CatppuccinMocha => "Catppuccin Mocha",
            Self::Nord => "Nord",
            Self::GruvboxDark => "Gruvbox",
            Self::RosePine => "Rosé Pine",
            Self::Kanagawa => "Kanagawa",
            Self::EverforestDark => "Everforest",
        }
    }

    pub const fn mode(self) -> ThemeMode {
        match self {
            Self::Paper
            | Self::SolarizedLight
            | Self::AyuLight
            | Self::GitHubLight
            | Self::CatppuccinLatte
            | Self::RosePineDawn
            | Self::EverforestLight => ThemeMode::Light,
            Self::Graphite
            | Self::TokyoNight
            | Self::Dracula
            | Self::CatppuccinMocha
            | Self::Nord
            | Self::GruvboxDark
            | Self::RosePine
            | Self::Kanagawa
            | Self::EverforestDark => ThemeMode::Dark,
        }
    }

    pub fn from_light_id(raw: &str) -> Self {
        let id = raw.trim();
        Self::LIGHT
            .into_iter()
            .find(|skin| skin.id().eq_ignore_ascii_case(id))
            .unwrap_or(Self::Paper)
    }

    pub fn from_dark_id(raw: &str) -> Self {
        let id = raw.trim();
        Self::DARK
            .into_iter()
            .find(|skin| skin.id().eq_ignore_ascii_case(id))
            .unwrap_or(Self::Graphite)
    }

    pub fn from_id(raw: &str) -> Option<Self> {
        let id = raw.trim();
        (!id.is_empty()).then(|| {
            Self::ALL
                .into_iter()
                .find(|skin| skin.id().eq_ignore_ascii_case(id))
        })?
    }

    pub fn preview(self) -> SkinPreview {
        let theme = KunTheme::for_skin(self);
        SkinPreview {
            sidebar: theme.sidebar,
            canvas: theme.canvas,
            line: theme.line,
            primary: theme.primary,
            selection: theme.selection,
            text: theme.text,
            muted: theme.muted,
            dots: theme.preview_dots,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThemeChoice {
    pub appearance: AppearanceMode,
    pub light_skin: ThemeSkin,
    pub dark_skin: ThemeSkin,
}

impl ThemeChoice {
    pub fn from_settings(settings: &kun_proto::Settings) -> Self {
        Self {
            appearance: AppearanceMode::from_str_or_dark(&settings.theme),
            light_skin: ThemeSkin::from_light_id(&settings.light_skin),
            dark_skin: ThemeSkin::from_dark_id(&settings.dark_skin),
        }
    }

    pub fn active_skin(self, resolved_mode: ThemeMode) -> ThemeSkin {
        match resolved_mode {
            ThemeMode::Light => self.light_skin,
            ThemeMode::Dark => self.dark_skin,
        }
    }

    pub fn resolve(self, window_appearance: WindowAppearance) -> ThemeSkin {
        self.active_skin(self.appearance.resolve(window_appearance))
    }

    pub fn with_appearance(mut self, mode: AppearanceMode) -> Self {
        self.appearance = mode;
        self
    }

    pub fn with_skin(mut self, skin: ThemeSkin) -> Self {
        match skin.mode() {
            ThemeMode::Light => self.light_skin = skin,
            ThemeMode::Dark => self.dark_skin = skin,
        }
        self
    }
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct KunTheme {
    pub mode: ThemeMode,
    pub skin: ThemeSkin,
    pub primary: Hsla,
    pub primary_hover: Hsla,
    pub primary_soft: Hsla,
    pub selection: Hsla,
    pub surface: Hsla,
    pub surface_hover: Hsla,
    pub surface_strong: Hsla,
    pub canvas: Hsla,
    pub sidebar: Hsla,
    pub line: Hsla,
    pub line_soft: Hsla,
    pub text: Hsla,
    pub text_inverse: Hsla,
    pub muted: Hsla,
    pub muted_strong: Hsla,
    pub success: Hsla,
    pub success_soft: Hsla,
    pub danger: Hsla,
    pub danger_hover: Hsla,
    pub danger_soft: Hsla,
    pub warning: Hsla,
    pub warning_soft: Hsla,
    pub muted_soft: Hsla,
    pub overlay: Hsla,
    pub preview_dots: [Hsla; 3],
    pub terminal: TerminalPalette,
    pub(crate) accent_text: Hsla,
    pub(crate) error_text: Hsla,
    pub(crate) warning_text: Hsla,
    pub(crate) success_text: Hsla,
    pub(crate) danger_foreground: Hsla,
}

pub fn hsla_from_terminal_rgb(color: TerminalRgb) -> Hsla {
    rgb(color.to_u32()).into()
}

pub fn hsla_from_terminal_rgb_alpha(color: TerminalRgb, alpha: u8) -> Hsla {
    let val = (color.to_u32() << 8) | (alpha as u32);
    rgba(val).into()
}

impl KunTheme {
    pub fn for_skin(skin: ThemeSkin) -> Self {
        skins::build_skin(skin)
    }

    pub fn secondary_text(&self) -> Hsla {
        match self.mode {
            ThemeMode::Dark => self.muted,
            ThemeMode::Light => self.muted_strong,
        }
    }

    pub fn accent_text(&self) -> Hsla {
        self.accent_text
    }

    pub fn error_text(&self) -> Hsla {
        self.error_text
    }

    pub fn warning_text(&self) -> Hsla {
        self.warning_text
    }

    pub fn success_text(&self) -> Hsla {
        self.success_text
    }

    pub fn danger_foreground(&self) -> Hsla {
        self.danger_foreground
    }

    #[cfg(test)]
    pub fn light() -> Self {
        Self::for_skin(ThemeSkin::Paper)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::Rgba;

    fn linearize(channel: f32) -> f32 {
        if channel <= 0.04045 {
            channel / 12.92
        } else {
            ((channel + 0.055) / 1.055).powf(2.4)
        }
    }

    fn composite_over(fg: Hsla, bg: Hsla) -> Hsla {
        let fg = Rgba::from(fg);
        let bg = Rgba::from(bg);
        let a = fg.a.clamp(0.0, 1.0);
        Rgba {
            r: fg.r * a + bg.r * (1.0 - a),
            g: fg.g * a + bg.g * (1.0 - a),
            b: fg.b * a + bg.b * (1.0 - a),
            a: 1.0,
        }
        .into()
    }

    fn luminance(color: Hsla) -> f32 {
        let rgba = Rgba::from(color);
        0.2126 * linearize(rgba.r) + 0.7152 * linearize(rgba.g) + 0.0722 * linearize(rgba.b)
    }

    fn contrast(a: Hsla, b: Hsla) -> f32 {
        let la = luminance(a);
        let lb = luminance(b);
        (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
    }

    #[test]
    fn skin_ids_round_trip_and_unknown_ids_fall_back_to_defaults() {
        for skin in ThemeSkin::LIGHT {
            assert_eq!(skin.mode(), ThemeMode::Light);
            assert_eq!(ThemeSkin::from_light_id(skin.id()), skin);
        }
        for skin in ThemeSkin::DARK {
            assert_eq!(skin.mode(), ThemeMode::Dark);
            assert_eq!(ThemeSkin::from_dark_id(skin.id()), skin);
        }
        assert_eq!(ThemeSkin::from_light_id("unknown"), ThemeSkin::Paper);
        assert_eq!(ThemeSkin::from_dark_id("unknown"), ThemeSkin::Graphite);
        assert_eq!(ThemeSkin::LIGHT.len(), 7);
        assert_eq!(ThemeSkin::DARK.len(), 9);
    }

    #[test]
    fn appearance_mode_resolves_system_window_appearances() {
        assert_eq!(
            AppearanceMode::System.resolve(WindowAppearance::Light),
            ThemeMode::Light
        );
        assert_eq!(
            AppearanceMode::System.resolve(WindowAppearance::VibrantLight),
            ThemeMode::Light
        );
        assert_eq!(
            AppearanceMode::System.resolve(WindowAppearance::Dark),
            ThemeMode::Dark
        );
        assert_eq!(
            AppearanceMode::System.resolve(WindowAppearance::VibrantDark),
            ThemeMode::Dark
        );

        let choice = ThemeChoice {
            appearance: AppearanceMode::System,
            light_skin: ThemeSkin::GitHubLight,
            dark_skin: ThemeSkin::TokyoNight,
        };
        assert_eq!(
            choice.resolve(WindowAppearance::Light),
            ThemeSkin::GitHubLight
        );
        assert_eq!(
            choice.resolve(WindowAppearance::Dark),
            ThemeSkin::TokyoNight
        );
    }

    #[test]
    fn every_skin_meets_wcag_aa_contrast_requirements() {
        let mut failures = Vec::new();
        for skin in ThemeSkin::ALL {
            let t = KunTheme::for_skin(skin);
            let name = skin.id();
            let mut check = |label: &str, fg: Hsla, bg: Hsla, min: f32| {
                let ratio = contrast(fg, bg);
                if ratio < min {
                    failures.push(format!("{name}: {label} = {ratio:.2} < {min:.1}"));
                }
            };

            check("text on canvas", t.text, t.canvas, 7.0);
            check("text on surface", t.text, t.surface, 7.0);
            check(
                "secondary_text on canvas",
                t.secondary_text(),
                t.canvas,
                4.5,
            );
            check(
                "secondary_text on surface",
                t.secondary_text(),
                t.surface,
                4.5,
            );

            let primary_soft_bg = composite_over(t.primary_soft, t.surface);
            check("accent_text on surface", t.accent_text(), t.surface, 4.5);
            check(
                "accent_text on primary_soft",
                t.accent_text(),
                primary_soft_bg,
                4.5,
            );

            check("text_inverse on primary", t.text_inverse, t.primary, 4.5);
            check(
                "danger_foreground on error_text",
                t.danger_foreground(),
                t.error_text(),
                4.5,
            );

            let danger_bg = composite_over(t.danger_soft, t.surface);
            check("error_text on surface", t.error_text(), t.surface, 4.5);
            check("error_text on danger_soft", t.error_text(), danger_bg, 4.5);

            let warning_bg = composite_over(t.warning_soft, t.surface);
            check("warning_text on surface", t.warning_text(), t.surface, 4.5);
            check(
                "warning_text on warning_soft",
                t.warning_text(),
                warning_bg,
                4.5,
            );

            let success_bg = composite_over(t.success_soft, t.surface);
            check("success_text on surface", t.success_text(), t.surface, 4.5);
            check(
                "success_text on success_soft",
                t.success_text(),
                success_bg,
                4.5,
            );

            let term_fg = hsla_from_terminal_rgb(t.terminal.foreground);
            let term_bg = hsla_from_terminal_rgb(t.terminal.background);
            check("terminal fg on bg", term_fg, term_bg, 7.0);

            let sel_on_surface = composite_over(t.selection, t.surface);
            check("text on selection (surface)", t.text, sel_on_surface, 4.5);
            let min_sel_pop = match t.mode {
                ThemeMode::Dark => 1.65,
                ThemeMode::Light => 1.25,
            };
            check("selection vs surface", sel_on_surface, t.surface, min_sel_pop);

            if t.mode == ThemeMode::Dark {
                let dark_input_bg = composite_over(t.line.opacity(0.7), t.surface);
                let sel_on_input = composite_over(t.selection, dark_input_bg);
                check("text on selection (dark input)", t.text, sel_on_input, 4.5);
            }

            let term_cursor = hsla_from_terminal_rgb(t.terminal.cursor);
            let min_cursor = match t.mode {
                ThemeMode::Dark => 4.5,
                ThemeMode::Light => 2.0,
            };
            check("terminal cursor on bg", term_cursor, term_bg, min_cursor);
        }
        assert!(
            failures.is_empty(),
            "contrast failures:\n{}",
            failures.join("\n")
        );
    }
}
