use gpui_kit::{Hsla, rgb, rgba};
use kun_terminal::{TerminalPalette, TerminalRgb};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeMode {
    Dark,
    Light,
}

impl ThemeMode {
    pub fn from_str_or_dark(raw: &str) -> Self {
        if raw.trim().eq_ignore_ascii_case("light") {
            Self::Light
        } else {
            Self::Dark
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Light => "light",
        }
    }

    pub fn toggled(self) -> Self {
        match self {
            Self::Dark => Self::Light,
            Self::Light => Self::Dark,
        }
    }
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct KunTheme {
    pub mode: ThemeMode,
    pub primary: Hsla,
    pub primary_hover: Hsla,
    pub primary_soft: Hsla,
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
    pub terminal: TerminalPalette,
}

pub fn hsla_from_terminal_rgb(color: TerminalRgb) -> Hsla {
    rgb(color.to_u32()).into()
}

pub fn hsla_from_terminal_rgb_alpha(color: TerminalRgb, alpha: u8) -> Hsla {
    let val = (color.to_u32() << 8) | (alpha as u32);
    rgba(val).into()
}

impl KunTheme {
    pub fn for_mode(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Dark => Self::dark(),
            ThemeMode::Light => Self::light(),
        }
    }

    pub fn secondary_text(&self) -> Hsla {
        match self.mode {
            ThemeMode::Dark => self.muted,
            ThemeMode::Light => self.muted_strong,
        }
    }

    pub fn accent_text(&self) -> Hsla {
        match self.mode {
            ThemeMode::Dark => rgb(0x91a7ff).into(),
            ThemeMode::Light => self.primary,
        }
    }

    pub fn error_text(&self) -> Hsla {
        match self.mode {
            ThemeMode::Dark => self.danger,
            ThemeMode::Light => rgb(0xb91c1c).into(),
        }
    }

    pub fn warning_text(&self) -> Hsla {
        match self.mode {
            ThemeMode::Dark => self.warning,
            ThemeMode::Light => rgb(0x92400e).into(),
        }
    }

    pub fn success_text(&self) -> Hsla {
        match self.mode {
            ThemeMode::Dark => self.success,
            ThemeMode::Light => rgb(0x047857).into(),
        }
    }

    pub fn danger_foreground(&self) -> Hsla {
        match self.mode {
            ThemeMode::Dark => self.canvas,
            ThemeMode::Light => self.text_inverse,
        }
    }

    /// Exact tokens from legacy `styles.css` (`:root[data-theme="dark"]`) + `App.tsx`.
    pub fn dark() -> Self {
        Self {
            mode: ThemeMode::Dark,
            primary: rgb(0x3168f4).into(),
            primary_hover: rgb(0x4f7cff).into(),
            primary_soft: rgb(0x172554).into(),
            surface: rgb(0x111827).into(),
            surface_hover: rgb(0x182235).into(),
            surface_strong: rgb(0x151c30).into(),
            canvas: rgb(0x0f172a).into(),
            sidebar: rgb(0x080d14).into(),
            line: rgb(0x273244).into(),
            line_soft: rgb(0x1f2937).into(),
            text: rgb(0xf8fafc).into(),
            text_inverse: rgb(0xffffff).into(),
            muted: rgb(0x8b96a8).into(),
            muted_strong: rgb(0xb7c0cf).into(),
            success: rgb(0x34d399).into(),
            success_soft: rgba(0x34d39924).into(),
            danger: rgb(0xfb7185).into(),
            danger_hover: rgb(0xfb8fa0).into(),
            danger_soft: rgba(0xfb718524).into(),
            warning: rgb(0xfbbf24).into(),
            warning_soft: rgba(0xfbbf2429).into(),
            muted_soft: rgba(0x8b96a824).into(),
            overlay: rgba(0x070913b8).into(),
            terminal: TerminalPalette::kun_dark(),
        }
    }

    /// Light palette based on legacy `styles.css` and `App.tsx`.
    pub fn light() -> Self {
        Self {
            mode: ThemeMode::Light,
            primary: rgb(0x1e3a8a).into(),
            primary_hover: rgb(0x2548a4).into(),
            primary_soft: rgb(0xdbeafe).into(),
            surface: rgb(0xffffff).into(),
            surface_hover: rgb(0xf9fafb).into(),
            surface_strong: rgb(0xf8fafc).into(),
            canvas: rgb(0xf3f4f6).into(),
            sidebar: rgb(0xe5e7eb).into(),
            line: rgb(0xd1d5db).into(),
            line_soft: rgb(0xe5e7eb).into(),
            text: rgb(0x374151).into(),
            text_inverse: rgb(0xffffff).into(),
            muted: rgb(0x9ca3af).into(),
            muted_strong: rgb(0x606978).into(),
            success: rgb(0x10b981).into(),
            success_soft: rgba(0x10b9811f).into(),
            danger: rgb(0xef4444).into(),
            danger_hover: rgb(0xdc2626).into(),
            danger_soft: rgb(0xfef2f2).into(),
            warning: rgb(0xf59e0b).into(),
            warning_soft: rgba(0xf59e0b24).into(),
            muted_soft: rgba(0x9ca3af1f).into(),
            overlay: rgba(0x1118275c).into(),
            terminal: TerminalPalette::kun_light(),
        }
    }
}
