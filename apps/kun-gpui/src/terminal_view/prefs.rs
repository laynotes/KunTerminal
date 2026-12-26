use gpui_kit::{App, Global};
use kun_proto::{
    DEFAULT_TERMINAL_FONT_FAMILY, DEFAULT_TERMINAL_LINE_HEIGHT_PERCENT,
    DEFAULT_TERMINAL_SCROLLBACK_LINES, Settings, TerminalBellMode, TerminalCursorStyle,
    TerminalRightClickAction,
};
use kun_terminal::TerminalCursorShape;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TerminalPreferences {
    pub font_size: i32,
    pub font_family: String,
    pub line_height_percent: u16,
    pub cursor_style: TerminalCursorStyle,
    pub cursor_blink: bool,
    pub copy_on_select: bool,
    pub right_click_action: TerminalRightClickAction,
    pub scrollback_lines: u32,
    pub confirm_multiline_paste: bool,
    pub selection_ask_ai: bool,
    pub option_as_meta: bool,
    pub shell: String,
    pub local_home: String,
    pub theme: String,
    pub bell: TerminalBellMode,
}

impl Global for TerminalPreferences {}

impl Default for TerminalPreferences {
    fn default() -> Self {
        Self {
            font_size: 14,
            font_family: DEFAULT_TERMINAL_FONT_FAMILY.to_owned(),
            line_height_percent: DEFAULT_TERMINAL_LINE_HEIGHT_PERCENT,
            cursor_style: TerminalCursorStyle::default(),
            cursor_blink: false,
            copy_on_select: true,
            right_click_action: TerminalRightClickAction::default(),
            scrollback_lines: DEFAULT_TERMINAL_SCROLLBACK_LINES,
            confirm_multiline_paste: false,
            selection_ask_ai: true,
            option_as_meta: true,
            shell: String::new(),
            local_home: String::new(),
            theme: String::new(),
            bell: TerminalBellMode::default(),
        }
    }
}

impl TerminalPreferences {
    pub fn from_settings(settings: &Settings) -> Self {
        Self {
            font_size: settings.terminal_font_size.clamp(10, 32),
            font_family: settings.terminal_font_family.clone(),
            line_height_percent: settings.terminal_line_height_percent.clamp(100, 200),
            cursor_style: settings.terminal_cursor_style,
            cursor_blink: settings.terminal_cursor_blink,
            copy_on_select: settings.terminal_copy_on_select,
            right_click_action: settings.terminal_right_click_action,
            scrollback_lines: settings.terminal_scrollback_lines.clamp(500, 100_000),
            confirm_multiline_paste: settings.terminal_confirm_multiline_paste,
            selection_ask_ai: settings.terminal_selection_ask_ai,
            option_as_meta: settings.terminal_option_as_meta,
            shell: settings.terminal_shell.trim().to_owned(),
            local_home: settings.local_home.trim().to_owned(),
            theme: settings.terminal_theme.trim().to_owned(),
            bell: settings.terminal_bell,
        }
    }

    pub fn init(settings: &Settings, cx: &mut App) {
        cx.set_global(Self::from_settings(settings));
    }

    pub fn cursor_shape(&self) -> TerminalCursorShape {
        match self.cursor_style {
            TerminalCursorStyle::Block => TerminalCursorShape::Block,
            TerminalCursorStyle::Underline => TerminalCursorShape::Underline,
            TerminalCursorStyle::Beam => TerminalCursorShape::Beam,
        }
    }
}
