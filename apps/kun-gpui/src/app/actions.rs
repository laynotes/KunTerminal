//! Application menu actions shared by the title-bar menus and keyboard shortcuts.

use std::collections::BTreeMap;
use std::rc::Rc;

use gpui_kit::base::GlobalState;
use gpui_kit::{
    Action, App, KeyBinding, KeyBindingContextPredicate, Keystroke, Menu, MenuItem,
    OperatingSystem, OwnedMenu, OwnedMenuItem, SharedString, Unbind, Window,
};

use super::KunTerminalApp;
use crate::app::MainTab;
use crate::terminal_workspace::Drawer;
use crate::views::settings::SettingsTab;
use kun_layout::SplitDirection;

gpui_kit::actions!(
    kun_actions,
    [
        NewLocalTab,
        QuickOpen,
        NewWindow,
        OpenSettings,
        CloseTabOrPane,
        ReopenClosedTab,
        SplitHorizontal,
        SplitVertical,
        FocusPrevPane,
        FocusNextPane,
        ToggleZoomPane,
        EqualizeSplits,
        FindInTerminal,
        ClearTerminal,
        ToggleForwards,
        ToggleHistory,
        ToggleCommands,
        ToggleAi,
        AskWithSelection,
        IncreaseFontSize,
        DecreaseFontSize,
        ResetFontSize,
        MinimizeWindow,
        ZoomWindow,
        ToggleFullScreen,
        CheckUpdates,
        OpenDiagnostics,
        OpenInteractiveGuide,
        OpenWebsite,
        OpenAbout,
    ]
);

pub(crate) const MIN_FONT_SIZE: i32 = 10;
pub(crate) const MAX_FONT_SIZE: i32 = 32;
pub(crate) const DEFAULT_FONT_SIZE: i32 = 14;

const TERMINAL_CONTEXT: &str = "TerminalView";

#[cfg(target_os = "macos")]
mod keys {
    pub const NEW_TAB: &str = "cmd-t";
    pub const QUICK_OPEN: &str = "cmd-p";
    pub const NEW_WINDOW: &str = "cmd-n";
    pub const OPEN_SETTINGS: &str = "cmd-,";
    pub const CLOSE_TAB: &str = "cmd-w";
    pub const REOPEN_TAB: &str = "cmd-shift-t";
    pub const SPLIT_HORIZONTAL: &str = "cmd-d";
    pub const SPLIT_VERTICAL: &str = "cmd-shift-d";
    pub const FOCUS_PREV_PANE: &str = "cmd-[";
    pub const FOCUS_NEXT_PANE: &str = "cmd-]";
    pub const TOGGLE_ZOOM_PANE: &str = "cmd-shift-enter";
    pub const EQUALIZE_SPLITS: &str = "cmd-shift-=";
    pub const FIND: &str = "cmd-f";
    pub const CLEAR: &str = "cmd-k";
    pub const TOGGLE_FORWARDS: &str = "cmd-alt-1";
    pub const TOGGLE_HISTORY: &str = "cmd-alt-2";
    pub const TOGGLE_COMMANDS: &str = "cmd-alt-3";
    pub const TOGGLE_AI: &str = "cmd-alt-4";
    pub const ASK_SELECTION: &str = "cmd-shift-l";
    pub const FONT_INCREASE: &str = "cmd-=";
    pub const FONT_DECREASE: &str = "cmd--";
    pub const FONT_RESET: &str = "cmd-0";
    pub const MINIMIZE: &str = "cmd-m";
    pub const FULLSCREEN: &str = "ctrl-cmd-f";
    pub const QUIT: &str = "cmd-q";
}

#[cfg(not(target_os = "macos"))]
mod keys {
    pub const NEW_TAB: &str = "ctrl-t";
    pub const QUICK_OPEN: &str = "ctrl-p";
    pub const NEW_WINDOW: &str = "ctrl-shift-n";
    pub const OPEN_SETTINGS: &str = "ctrl-,";
    pub const CLOSE_TAB: &str = "ctrl-w";
    pub const REOPEN_TAB: &str = "ctrl-shift-t";
    pub const SPLIT_HORIZONTAL: &str = "ctrl-shift-d";
    pub const SPLIT_VERTICAL: &str = "ctrl-shift-e";
    pub const FOCUS_PREV_PANE: &str = "ctrl-alt-left";
    pub const FOCUS_NEXT_PANE: &str = "ctrl-alt-right";
    pub const TOGGLE_ZOOM_PANE: &str = "ctrl-shift-z";
    pub const EQUALIZE_SPLITS: &str = "ctrl-shift-=";
    pub const FIND: &str = "ctrl-f";
    pub const CLEAR: &str = "ctrl-shift-k";
    pub const TOGGLE_FORWARDS: &str = "ctrl-alt-1";
    pub const TOGGLE_HISTORY: &str = "ctrl-alt-2";
    pub const TOGGLE_COMMANDS: &str = "ctrl-alt-3";
    pub const TOGGLE_AI: &str = "ctrl-alt-4";
    pub const ASK_SELECTION: &str = "ctrl-shift-l";
    pub const FONT_INCREASE: &str = "ctrl-=";
    pub const FONT_DECREASE: &str = "ctrl--";
    pub const FONT_RESET: &str = "ctrl-0";
    pub const QUIT: &str = "ctrl-q";
}

/// Shortcut groups shown in Settings and used to keep related commands together.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ShortcutGroup {
    Session,
    Terminal,
    View,
}

impl ShortcutGroup {
    pub(crate) const ALL: [Self; 3] = [Self::Session, Self::Terminal, Self::View];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Session => t("会话", "Session"),
            Self::Terminal => t("终端", "Terminal"),
            Self::View => t("视图", "View"),
        }
    }
}

/// One rebindable keyboard shortcut: its persisted id, display label, platform
/// default chord and the action it dispatches.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ShortcutDef {
    pub(crate) id: &'static str,
    pub(crate) group: ShortcutGroup,
    zh: &'static str,
    en: &'static str,
    default_chord: &'static str,
    context: Option<&'static str>,
    command: MenuCommand,
}

impl ShortcutDef {
    pub(crate) fn label(&self) -> &'static str {
        t(self.zh, self.en)
    }

    pub(crate) fn default_chord(&self) -> &'static str {
        self.default_chord
    }

    // Match the order used by Keystroke::unparse when recording a chord.
    // For example, macOS records cmd-alt-4 as alt-cmd-4.
    pub(crate) fn normalized_default(&self, os: OperatingSystem) -> String {
        valid_chord(self.default_chord(), os).unwrap_or_else(|| self.default_chord().to_owned())
    }

    /// Chord overridden in config, normalized for the host OS, when it differs
    /// from the platform default.
    pub(crate) fn override_chord(
        &self,
        overrides: &BTreeMap<String, String>,
        os: OperatingSystem,
    ) -> Option<String> {
        let chord = valid_chord(overrides.get(self.id)?, os)?;
        (chord != self.normalized_default(os) && self.accepts_chord(&chord, os)).then_some(chord)
    }

    pub(crate) fn accepts_chord(&self, chord: &str, os: OperatingSystem) -> bool {
        if !matches!(self.command, MenuCommand::AskWithSelection) {
            return true;
        }
        // These shortcuts are handled by the terminal itself, outside SHORTCUTS.
        chord != "ctrl-c"
            && match os {
                OperatingSystem::Mac => !matches!(chord, "cmd-c" | "cmd-v"),
                _ => !matches!(chord, "ctrl-shift-c" | "ctrl-shift-v"),
            }
    }
}

pub(crate) const SHORTCUTS: &[ShortcutDef] = &[
    ShortcutDef {
        id: "newLocalTab",
        group: ShortcutGroup::Session,
        zh: "新建本地终端标签",
        en: "New Local Terminal Tab",
        default_chord: keys::NEW_TAB,
        context: None,
        command: MenuCommand::NewLocalTab,
    },
    ShortcutDef {
        id: "quickOpen",
        group: ShortcutGroup::Session,
        zh: "快速连接…",
        en: "Quick Connect…",
        default_chord: keys::QUICK_OPEN,
        context: None,
        command: MenuCommand::QuickOpen,
    },
    ShortcutDef {
        id: "newWindow",
        group: ShortcutGroup::Session,
        zh: "新建窗口",
        en: "New Window",
        default_chord: keys::NEW_WINDOW,
        context: None,
        command: MenuCommand::NewWindow,
    },
    ShortcutDef {
        id: "openSettings",
        group: ShortcutGroup::Session,
        zh: "设置…",
        en: "Settings…",
        default_chord: keys::OPEN_SETTINGS,
        context: None,
        command: MenuCommand::OpenSettings,
    },
    ShortcutDef {
        id: "closeTabOrPane",
        group: ShortcutGroup::Session,
        zh: "关闭标签或窗格",
        en: "Close Tab or Pane",
        default_chord: keys::CLOSE_TAB,
        context: Some(TERMINAL_CONTEXT),
        command: MenuCommand::CloseTabOrPane,
    },
    ShortcutDef {
        id: "reopenClosedTab",
        group: ShortcutGroup::Session,
        zh: "重新打开关闭的标签",
        en: "Reopen Closed Tab",
        default_chord: keys::REOPEN_TAB,
        context: Some(TERMINAL_CONTEXT),
        command: MenuCommand::ReopenClosedTab,
    },
    ShortcutDef {
        id: "quit",
        group: ShortcutGroup::Session,
        zh: "退出",
        en: "Quit",
        default_chord: keys::QUIT,
        context: None,
        command: MenuCommand::Quit,
    },
    ShortcutDef {
        id: "splitHorizontal",
        group: ShortcutGroup::Terminal,
        zh: "左右分屏",
        en: "Split Left/Right",
        default_chord: keys::SPLIT_HORIZONTAL,
        context: Some(TERMINAL_CONTEXT),
        command: MenuCommand::SplitHorizontal,
    },
    ShortcutDef {
        id: "splitVertical",
        group: ShortcutGroup::Terminal,
        zh: "上下分屏",
        en: "Split Up/Down",
        default_chord: keys::SPLIT_VERTICAL,
        context: Some(TERMINAL_CONTEXT),
        command: MenuCommand::SplitVertical,
    },
    ShortcutDef {
        id: "focusPrevPane",
        group: ShortcutGroup::Terminal,
        zh: "切换到上一窗格",
        en: "Focus Previous Pane",
        default_chord: keys::FOCUS_PREV_PANE,
        context: Some(TERMINAL_CONTEXT),
        command: MenuCommand::FocusPrevPane,
    },
    ShortcutDef {
        id: "focusNextPane",
        group: ShortcutGroup::Terminal,
        zh: "切换到下一窗格",
        en: "Focus Next Pane",
        default_chord: keys::FOCUS_NEXT_PANE,
        context: Some(TERMINAL_CONTEXT),
        command: MenuCommand::FocusNextPane,
    },
    ShortcutDef {
        id: "toggleZoomPane",
        group: ShortcutGroup::Terminal,
        zh: "放大或还原当前窗格",
        en: "Zoom or Restore Pane",
        default_chord: keys::TOGGLE_ZOOM_PANE,
        context: Some(TERMINAL_CONTEXT),
        command: MenuCommand::ToggleZoomPane,
    },
    ShortcutDef {
        id: "equalizeSplits",
        group: ShortcutGroup::Terminal,
        zh: "均分窗格",
        en: "Equalize Split Panes",
        default_chord: keys::EQUALIZE_SPLITS,
        context: Some(TERMINAL_CONTEXT),
        command: MenuCommand::EqualizeSplits,
    },
    ShortcutDef {
        id: "findInTerminal",
        group: ShortcutGroup::Terminal,
        zh: "终端搜索",
        en: "Find in Terminal",
        default_chord: keys::FIND,
        context: Some(TERMINAL_CONTEXT),
        command: MenuCommand::FindInTerminal,
    },
    ShortcutDef {
        id: "clearTerminal",
        group: ShortcutGroup::Terminal,
        zh: "清空终端缓冲区",
        en: "Clear Terminal Buffer",
        default_chord: keys::CLEAR,
        context: Some(TERMINAL_CONTEXT),
        command: MenuCommand::ClearTerminal,
    },
    ShortcutDef {
        id: "askWithSelection",
        group: ShortcutGroup::Terminal,
        zh: "带选区问 AI",
        en: "Ask AI about Selection",
        default_chord: keys::ASK_SELECTION,
        context: Some(TERMINAL_CONTEXT),
        command: MenuCommand::AskWithSelection,
    },
    ShortcutDef {
        id: "toggleForwards",
        group: ShortcutGroup::View,
        zh: "端口转发",
        en: "Port Forwarding",
        default_chord: keys::TOGGLE_FORWARDS,
        context: None,
        command: MenuCommand::ToggleForwards,
    },
    ShortcutDef {
        id: "toggleHistory",
        group: ShortcutGroup::View,
        zh: "命令历史",
        en: "Command History",
        default_chord: keys::TOGGLE_HISTORY,
        context: None,
        command: MenuCommand::ToggleHistory,
    },
    ShortcutDef {
        id: "toggleCommands",
        group: ShortcutGroup::View,
        zh: "快捷命令",
        en: "Quick Commands",
        default_chord: keys::TOGGLE_COMMANDS,
        context: None,
        command: MenuCommand::ToggleCommands,
    },
    ShortcutDef {
        id: "toggleAi",
        group: ShortcutGroup::View,
        zh: "AI 助手",
        en: "AI Copilot",
        default_chord: keys::TOGGLE_AI,
        context: None,
        command: MenuCommand::ToggleAi,
    },
    ShortcutDef {
        id: "increaseFontSize",
        group: ShortcutGroup::View,
        zh: "放大字号",
        en: "Increase Font Size",
        default_chord: keys::FONT_INCREASE,
        context: Some(TERMINAL_CONTEXT),
        command: MenuCommand::IncreaseFontSize,
    },
    ShortcutDef {
        id: "decreaseFontSize",
        group: ShortcutGroup::View,
        zh: "缩小字号",
        en: "Decrease Font Size",
        default_chord: keys::FONT_DECREASE,
        context: Some(TERMINAL_CONTEXT),
        command: MenuCommand::DecreaseFontSize,
    },
    ShortcutDef {
        id: "resetFontSize",
        group: ShortcutGroup::View,
        zh: "重置字号",
        en: "Reset Font Size",
        default_chord: keys::FONT_RESET,
        context: Some(TERMINAL_CONTEXT),
        command: MenuCommand::ResetFontSize,
    },
];

pub(crate) fn shortcut_def(id: &str) -> Option<&'static ShortcutDef> {
    SHORTCUTS.iter().find(|def| def.id == id)
}

/// Effective chord for a shortcut: a valid override from config, or its default.
pub(crate) fn current_chord(
    def: &ShortcutDef,
    overrides: &BTreeMap<String, String>,
    os: OperatingSystem,
) -> String {
    def.override_chord(overrides, os)
        .unwrap_or_else(|| def.normalized_default(os))
}

fn is_modifier_key(key: &str) -> bool {
    matches!(
        key,
        "control" | "shift" | "alt" | "platform" | "cmd" | "super" | "win" | "meta" | "fn"
    )
}

fn is_function_key(key: &str) -> bool {
    key.strip_prefix('f')
        .and_then(|n| n.parse::<u8>().ok())
        .is_some_and(|n| (1..=24).contains(&n))
}

/// Parses and normalizes a shortcut chord such as `ctrl-shift-t`. Requires a
/// non-shift modifier (or a function key) so plain typing cannot be captured.
pub(crate) fn valid_chord(chord: &str, os: OperatingSystem) -> Option<String> {
    let chord = chord.trim();
    if chord.is_empty() || chord.chars().any(char::is_whitespace) {
        return None;
    }
    let keystroke = Keystroke::parse_with_os(chord, os).ok()?;
    if keystroke.key.is_empty() || is_modifier_key(&keystroke.key) {
        return None;
    }
    let has_modifier = keystroke.modifiers.control
        || keystroke.modifiers.alt
        || keystroke.modifiers.platform
        || keystroke.modifiers.function
        || is_function_key(&keystroke.key);
    if !has_modifier {
        return None;
    }
    Some(keystroke.unparse(os))
}

/// Formats a chord for display in the shortcut editor.
pub(crate) fn format_shortcut(chord: &str, os: OperatingSystem) -> String {
    let Ok(keystroke) = Keystroke::parse_with_os(chord, os) else {
        return chord.to_owned();
    };
    let mac = os == OperatingSystem::Mac;
    let key = match keystroke.key.as_str() {
        "escape" => "Esc".to_owned(),
        "enter" => "Enter".to_owned(),
        "tab" => "Tab".to_owned(),
        "space" => "Space".to_owned(),
        "backspace" => "Backspace".to_owned(),
        "delete" => "Delete".to_owned(),
        "insert" => "Insert".to_owned(),
        "home" => "Home".to_owned(),
        "end" => "End".to_owned(),
        "pageup" => "Page Up".to_owned(),
        "pagedown" => "Page Down".to_owned(),
        "up" => if mac { "↑" } else { "Up" }.to_owned(),
        "down" => if mac { "↓" } else { "Down" }.to_owned(),
        "left" => if mac { "←" } else { "Left" }.to_owned(),
        "right" => if mac { "→" } else { "Right" }.to_owned(),
        key => key.to_ascii_uppercase(),
    };
    if mac {
        let mut prefix = String::new();
        if keystroke.modifiers.control {
            prefix.push('⌃');
        }
        if keystroke.modifiers.alt {
            prefix.push('⌥');
        }
        if keystroke.modifiers.shift {
            prefix.push('⇧');
        }
        if keystroke.modifiers.platform {
            prefix.push('⌘');
        }
        format!("{prefix}{key}")
    } else {
        let mut parts = Vec::new();
        if keystroke.modifiers.control {
            parts.push("Ctrl".to_owned());
        }
        if keystroke.modifiers.alt {
            parts.push("Alt".to_owned());
        }
        if keystroke.modifiers.shift {
            parts.push("Shift".to_owned());
        }
        if keystroke.modifiers.platform {
            parts.push(
                if os == OperatingSystem::Windows {
                    "Win"
                } else {
                    "Super"
                }
                .to_owned(),
            );
        }
        if keystroke.modifiers.function {
            parts.push("Fn".to_owned());
        }
        parts.push(key);
        parts.join("+")
    }
}

#[derive(Default)]
struct AppliedShortcuts(BTreeMap<String, String>);

impl gpui_kit::Global for AppliedShortcuts {}

fn context_predicate(def: &ShortcutDef) -> Option<Rc<KeyBindingContextPredicate>> {
    def.context.map(|context| {
        Rc::new(KeyBindingContextPredicate::parse(context).expect("static shortcut context parses"))
    })
}

/// Registers the application's shortcuts, honoring valid overrides from config.
pub(crate) fn bind_keys(cx: &mut App, overrides: &BTreeMap<String, String>) {
    if cx.has_global::<AppliedShortcuts>() {
        return;
    }
    let os = cx.platform_info().os;
    let mut applied = BTreeMap::new();
    let mut bindings = Vec::new();
    for def in SHORTCUTS {
        let chord = current_chord(def, overrides, os);
        if let Ok(binding) = KeyBinding::load(
            &chord,
            def.command.boxed(),
            context_predicate(def),
            false,
            None,
            cx,
        ) {
            bindings.push(binding);
        }
        applied.insert(def.id.to_owned(), chord);
    }
    #[cfg(target_os = "macos")]
    {
        bindings.push(KeyBinding::new(keys::MINIMIZE, MinimizeWindow, None));
        bindings.push(KeyBinding::new(keys::FULLSCREEN, ToggleFullScreen, None));
    }
    cx.bind_keys(bindings);
    cx.set_global(AppliedShortcuts(applied));
}

/// Applies shortcut overrides changed in Settings without rebuilding the whole
/// keymap: the previous chord is unbound for that action and the new chord is
/// added afterwards.
pub(crate) fn apply_shortcut_overrides(cx: &mut App, overrides: &BTreeMap<String, String>) {
    if !cx.has_global::<AppliedShortcuts>() {
        bind_keys(cx, overrides);
        return;
    }
    let os = cx.platform_info().os;
    let previous = cx.global::<AppliedShortcuts>().0.clone();
    let mut applied = previous.clone();
    let mut bindings = Vec::new();
    for def in SHORTCUTS {
        let desired = current_chord(def, overrides, os);
        let previous_chord = previous
            .get(def.id)
            .cloned()
            .unwrap_or_else(|| def.normalized_default(os));
        if desired == previous_chord {
            continue;
        }
        let action = def.command.boxed();
        let action_name: SharedString = action.name().into();
        if let Ok(unbind) = KeyBinding::load(
            &previous_chord,
            Box::new(Unbind(action_name)),
            context_predicate(def),
            false,
            None,
            cx,
        ) {
            bindings.push(unbind);
        }
        if let Ok(binding) =
            KeyBinding::load(&desired, action, context_predicate(def), false, None, cx)
        {
            bindings.push(binding);
            applied.insert(def.id.to_owned(), desired);
        }
    }
    if !bindings.is_empty() {
        cx.bind_keys(bindings);
    }
    cx.set_global(AppliedShortcuts(applied));
}

/// Which parts of the app are currently visible, so menu commands that only
/// apply to some pages can be disabled there, the way native macOS menus do.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct MenuState {
    pub(crate) terminal_page: bool,
    pub(crate) has_terminal_tab: bool,
    pub(crate) has_split_panes: bool,
    pub(crate) pane_zoomed: bool,
    pub(crate) last_closed_tab: Option<String>,
    pub(crate) terminal_font: bool,
    pub(crate) font_size: i32,
    pub(crate) drawer: Option<Drawer>,
    pub(crate) quick_open_blocked: bool,
    pub(crate) provider_editor_open: bool,
}

fn t(zh: &'static str, en: &'static str) -> &'static str {
    if crate::i18n::english() { en } else { zh }
}

/// A command a title-bar menu item runs. Native menus and the in-window menu
/// bar both build from the same list, so their enabled state never drifts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MenuCommand {
    NewLocalTab,
    QuickOpen,
    NewWindow,
    OpenSettings,
    CloseTabOrPane,
    ReopenClosedTab,
    SplitHorizontal,
    SplitVertical,
    FocusPrevPane,
    FocusNextPane,
    ToggleZoomPane,
    EqualizeSplits,
    FindInTerminal,
    ClearTerminal,
    ToggleForwards,
    ToggleHistory,
    ToggleCommands,
    ToggleAi,
    AskWithSelection,
    IncreaseFontSize,
    DecreaseFontSize,
    ResetFontSize,
    #[cfg(target_os = "macos")]
    MinimizeWindow,
    #[cfg(target_os = "macos")]
    ZoomWindow,
    #[cfg(target_os = "macos")]
    ToggleFullScreen,
    CheckUpdates,
    OpenDiagnostics,
    OpenInteractiveGuide,
    OpenWebsite,
    OpenAbout,
    Quit,
}

impl MenuCommand {
    pub(crate) fn boxed(self) -> Box<dyn Action> {
        match self {
            Self::NewLocalTab => Box::new(NewLocalTab),
            Self::QuickOpen => Box::new(QuickOpen),
            Self::NewWindow => Box::new(NewWindow),
            Self::OpenSettings => Box::new(OpenSettings),
            Self::CloseTabOrPane => Box::new(CloseTabOrPane),
            Self::ReopenClosedTab => Box::new(ReopenClosedTab),
            Self::SplitHorizontal => Box::new(SplitHorizontal),
            Self::SplitVertical => Box::new(SplitVertical),
            Self::FocusPrevPane => Box::new(FocusPrevPane),
            Self::FocusNextPane => Box::new(FocusNextPane),
            Self::ToggleZoomPane => Box::new(ToggleZoomPane),
            Self::EqualizeSplits => Box::new(EqualizeSplits),
            Self::FindInTerminal => Box::new(FindInTerminal),
            Self::ClearTerminal => Box::new(ClearTerminal),
            Self::ToggleForwards => Box::new(ToggleForwards),
            Self::ToggleHistory => Box::new(ToggleHistory),
            Self::ToggleCommands => Box::new(ToggleCommands),
            Self::ToggleAi => Box::new(ToggleAi),
            Self::AskWithSelection => Box::new(AskWithSelection),
            Self::IncreaseFontSize => Box::new(IncreaseFontSize),
            Self::DecreaseFontSize => Box::new(DecreaseFontSize),
            Self::ResetFontSize => Box::new(ResetFontSize),
            #[cfg(target_os = "macos")]
            Self::MinimizeWindow => Box::new(MinimizeWindow),
            #[cfg(target_os = "macos")]
            Self::ZoomWindow => Box::new(ZoomWindow),
            #[cfg(target_os = "macos")]
            Self::ToggleFullScreen => Box::new(ToggleFullScreen),
            Self::CheckUpdates => Box::new(CheckUpdates),
            Self::OpenDiagnostics => Box::new(OpenDiagnostics),
            Self::OpenInteractiveGuide => Box::new(OpenInteractiveGuide),
            Self::OpenWebsite => Box::new(OpenWebsite),
            Self::OpenAbout => Box::new(OpenAbout),
            Self::Quit => Box::new(crate::Quit),
        }
    }

    fn native_item(self, label: SharedString, disabled: bool, checked: bool) -> MenuItem {
        let item = match self {
            Self::NewLocalTab => MenuItem::action(label, NewLocalTab),
            Self::QuickOpen => MenuItem::action(label, QuickOpen),
            Self::NewWindow => MenuItem::action(label, NewWindow),
            Self::OpenSettings => MenuItem::action(label, OpenSettings),
            Self::CloseTabOrPane => MenuItem::action(label, CloseTabOrPane),
            Self::ReopenClosedTab => MenuItem::action(label, ReopenClosedTab),
            Self::SplitHorizontal => MenuItem::action(label, SplitHorizontal),
            Self::SplitVertical => MenuItem::action(label, SplitVertical),
            Self::FocusPrevPane => MenuItem::action(label, FocusPrevPane),
            Self::FocusNextPane => MenuItem::action(label, FocusNextPane),
            Self::ToggleZoomPane => MenuItem::action(label, ToggleZoomPane),
            Self::EqualizeSplits => MenuItem::action(label, EqualizeSplits),
            Self::FindInTerminal => MenuItem::action(label, FindInTerminal),
            Self::ClearTerminal => MenuItem::action(label, ClearTerminal),
            Self::ToggleForwards => MenuItem::action(label, ToggleForwards),
            Self::ToggleHistory => MenuItem::action(label, ToggleHistory),
            Self::ToggleCommands => MenuItem::action(label, ToggleCommands),
            Self::ToggleAi => MenuItem::action(label, ToggleAi),
            Self::AskWithSelection => MenuItem::action(label, AskWithSelection),
            Self::IncreaseFontSize => MenuItem::action(label, IncreaseFontSize),
            Self::DecreaseFontSize => MenuItem::action(label, DecreaseFontSize),
            Self::ResetFontSize => MenuItem::action(label, ResetFontSize),
            #[cfg(target_os = "macos")]
            Self::MinimizeWindow => MenuItem::action(label, MinimizeWindow),
            #[cfg(target_os = "macos")]
            Self::ZoomWindow => MenuItem::action(label, ZoomWindow),
            #[cfg(target_os = "macos")]
            Self::ToggleFullScreen => MenuItem::action(label, ToggleFullScreen),
            Self::CheckUpdates => MenuItem::action(label, CheckUpdates),
            Self::OpenDiagnostics => MenuItem::action(label, OpenDiagnostics),
            Self::OpenInteractiveGuide => MenuItem::action(label, OpenInteractiveGuide),
            Self::OpenWebsite => MenuItem::action(label, OpenWebsite),
            Self::OpenAbout => MenuItem::action(label, OpenAbout),
            Self::Quit => MenuItem::action(label, crate::Quit),
        };
        item.disabled(disabled).checked(checked)
    }
}

#[cfg(target_os = "macos")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OsEditAction {
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    SelectAll,
}

#[cfg(target_os = "macos")]
impl OsEditAction {
    fn native_item(self, label: SharedString) -> MenuItem {
        use gpui_kit::OsAction;
        use gpui_kit::component::input;
        match self {
            Self::Undo => MenuItem::os_action(label, input::Undo, OsAction::Undo),
            Self::Redo => MenuItem::os_action(label, input::Redo, OsAction::Redo),
            Self::Cut => MenuItem::os_action(label, input::Cut, OsAction::Cut),
            Self::Copy => MenuItem::os_action(label, input::Copy, OsAction::Copy),
            Self::Paste => MenuItem::os_action(label, input::Paste, OsAction::Paste),
            Self::SelectAll => MenuItem::os_action(label, input::SelectAll, OsAction::SelectAll),
        }
    }
}

/// One entry of a title-bar menu.
#[derive(Clone)]
pub(crate) enum MenuEntry {
    Separator,
    Action {
        label: SharedString,
        command: MenuCommand,
        disabled: bool,
        checked: bool,
    },
    #[cfg(target_os = "macos")]
    OsAction {
        label: SharedString,
        action: OsEditAction,
    },
    #[cfg(target_os = "macos")]
    OsSubmenu {
        label: SharedString,
        menu_type: gpui_kit::SystemMenuType,
    },
}

impl MenuEntry {
    fn action(label: impl Into<SharedString>, command: MenuCommand) -> Self {
        Self::Action {
            label: label.into(),
            command,
            disabled: false,
            checked: false,
        }
    }

    #[cfg(target_os = "macos")]
    fn os_action(label: &'static str, action: OsEditAction) -> Self {
        Self::OsAction {
            label: label.into(),
            action,
        }
    }

    fn disabled(mut self, disabled: bool) -> Self {
        if let Self::Action { disabled: d, .. } = &mut self {
            *d = disabled;
        }
        self
    }

    fn checked(mut self, checked: bool) -> Self {
        if let Self::Action { checked: c, .. } = &mut self {
            *c = checked;
        }
        self
    }
}

/// A title-bar menu shared by the native menu (macOS) and the in-window menu
/// bar (Windows/Linux).
#[derive(Clone)]
pub(crate) struct MenuSpec {
    pub(crate) name: SharedString,
    pub(crate) entries: Vec<MenuEntry>,
}

impl MenuSpec {
    fn new(name: &'static str) -> Self {
        Self {
            name: name.into(),
            entries: Vec::new(),
        }
    }

    fn entries(mut self, entries: impl IntoIterator<Item = MenuEntry>) -> Self {
        self.entries = entries.into_iter().collect();
        self
    }

    fn native_menu(&self) -> Menu {
        Menu::new(self.name.clone()).items(self.entries.iter().map(|entry| match entry {
            MenuEntry::Separator => MenuItem::separator(),
            MenuEntry::Action {
                label,
                command,
                disabled,
                checked,
            } => command.native_item(label.clone(), *disabled, *checked),
            #[cfg(target_os = "macos")]
            MenuEntry::OsAction { label, action } => action.native_item(label.clone()),
            #[cfg(target_os = "macos")]
            MenuEntry::OsSubmenu { label, menu_type } => {
                MenuItem::os_submenu(label.clone(), *menu_type)
            }
        }))
    }

    fn owned_menu(&self) -> OwnedMenu {
        OwnedMenu {
            name: self.name.clone(),
            items: self
                .entries
                .iter()
                .filter_map(|entry| match entry {
                    MenuEntry::Separator => Some(OwnedMenuItem::Separator),
                    MenuEntry::Action {
                        label,
                        command,
                        disabled,
                        checked,
                    } => Some(OwnedMenuItem::Action {
                        name: label.to_string(),
                        action: command.boxed(),
                        os_action: None,
                        checked: *checked,
                        disabled: *disabled,
                    }),
                    #[cfg(target_os = "macos")]
                    MenuEntry::OsAction { label, action } => {
                        match action.native_item(label.clone()).owned() {
                            item => Some(item),
                        }
                    }
                    #[cfg(target_os = "macos")]
                    MenuEntry::OsSubmenu { label, menu_type } => {
                        Some(OwnedMenuItem::SystemMenu(gpui_kit::OwnedOsMenu {
                            name: label.clone(),
                            menu_type: *menu_type,
                        }))
                    }
                })
                .collect(),
            disabled: false,
        }
    }
}

fn build_menus(state: MenuState) -> Vec<MenuSpec> {
    let terminal_ready = state.terminal_page && state.has_terminal_tab;
    let terminal_page = state.terminal_page;
    let drawer_open = |drawer: Drawer| state.drawer == Some(drawer);
    let modal_blocked = state.provider_editor_open;
    let reopen_label = match state.last_closed_tab.as_deref() {
        Some(title) if terminal_page => {
            if crate::i18n::english() {
                format!("Reopen “{title}”")
            } else {
                format!("重新打开「{title}」")
            }
        }
        _ => t("重新打开关闭的标签", "Reopen Closed Tab").to_owned(),
    };

    #[cfg_attr(target_os = "macos", allow(unused_mut))]
    let mut session_entries = vec![
        MenuEntry::action(
            t("新建本地终端标签", "New Local Terminal Tab"),
            MenuCommand::NewLocalTab,
        )
        .disabled(modal_blocked),
        MenuEntry::action(t("快速连接…", "Quick Connect…"), MenuCommand::QuickOpen)
            .disabled(state.quick_open_blocked),
        MenuEntry::action(t("新建窗口", "New Window"), MenuCommand::NewWindow),
        MenuEntry::Separator,
        MenuEntry::action(
            t("关闭标签或窗格", "Close Tab or Pane"),
            MenuCommand::CloseTabOrPane,
        )
        .disabled(!terminal_ready),
        MenuEntry::action(reopen_label, MenuCommand::ReopenClosedTab)
            .disabled(!terminal_page || state.last_closed_tab.is_none()),
    ];

    let split_ready = terminal_ready && state.has_split_panes;
    let terminal_entries = [
        MenuEntry::action(
            t("左右分屏", "Split Left/Right"),
            MenuCommand::SplitHorizontal,
        )
        .disabled(!terminal_ready),
        MenuEntry::action(t("上下分屏", "Split Up/Down"), MenuCommand::SplitVertical)
            .disabled(!terminal_ready),
        MenuEntry::Separator,
        MenuEntry::action(
            t("切换到上一窗格", "Focus Previous Pane"),
            MenuCommand::FocusPrevPane,
        )
        .disabled(!split_ready),
        MenuEntry::action(
            t("切换到下一窗格", "Focus Next Pane"),
            MenuCommand::FocusNextPane,
        )
        .disabled(!split_ready),
        MenuEntry::action(
            if state.pane_zoomed {
                t("还原分屏", "Restore Split Layout")
            } else {
                t("放大当前窗格", "Zoom Active Pane")
            },
            MenuCommand::ToggleZoomPane,
        )
        .disabled(!split_ready)
        .checked(state.pane_zoomed),
        MenuEntry::action(
            t("均分窗格", "Equalize Split Panes"),
            MenuCommand::EqualizeSplits,
        )
        .disabled(!split_ready),
        MenuEntry::Separator,
        MenuEntry::action(
            t("终端搜索", "Find in Terminal"),
            MenuCommand::FindInTerminal,
        )
        .disabled(!terminal_ready),
        MenuEntry::action(
            t("清空终端缓冲区", "Clear Terminal Buffer"),
            MenuCommand::ClearTerminal,
        )
        .disabled(!terminal_ready),
    ];

    let view_entries = vec![
        MenuEntry::action(
            t("端口转发", "Port Forwarding"),
            MenuCommand::ToggleForwards,
        )
        .disabled(modal_blocked)
        .checked(drawer_open(Drawer::Forwards)),
        MenuEntry::action(t("命令历史", "Command History"), MenuCommand::ToggleHistory)
            .disabled(modal_blocked)
            .checked(drawer_open(Drawer::History)),
        MenuEntry::action(t("快捷命令", "Quick Commands"), MenuCommand::ToggleCommands)
            .disabled(modal_blocked)
            .checked(drawer_open(Drawer::Commands)),
        MenuEntry::action(t("AI 助手", "AI Copilot"), MenuCommand::ToggleAi)
            .disabled(modal_blocked)
            .checked(drawer_open(Drawer::Ai)),
        MenuEntry::Separator,
        MenuEntry::action(
            t("放大字号", "Increase Font Size"),
            MenuCommand::IncreaseFontSize,
        )
        .disabled(!state.terminal_font || state.font_size >= MAX_FONT_SIZE),
        MenuEntry::action(
            t("缩小字号", "Decrease Font Size"),
            MenuCommand::DecreaseFontSize,
        )
        .disabled(!state.terminal_font || state.font_size <= MIN_FONT_SIZE),
        MenuEntry::action(
            t("重置字号（14 px）", "Reset Font Size (14 px)"),
            MenuCommand::ResetFontSize,
        )
        .disabled(!state.terminal_font || state.font_size == DEFAULT_FONT_SIZE),
    ];

    #[cfg(target_os = "macos")]
    {
        vec![
            MenuSpec::new("KunTerminal").entries([
                MenuEntry::action(
                    t("关于 KunTerminal", "About KunTerminal"),
                    MenuCommand::OpenAbout,
                )
                .disabled(modal_blocked),
                MenuEntry::action(
                    t("检查更新…", "Check for Updates…"),
                    MenuCommand::CheckUpdates,
                ),
                MenuEntry::Separator,
                MenuEntry::action(t("设置…", "Settings…"), MenuCommand::OpenSettings)
                    .disabled(modal_blocked),
                MenuEntry::Separator,
                MenuEntry::OsSubmenu {
                    label: t("服务", "Services").into(),
                    menu_type: gpui_kit::SystemMenuType::Services,
                },
                MenuEntry::Separator,
                MenuEntry::action(t("退出 KunTerminal", "Quit KunTerminal"), MenuCommand::Quit),
            ]),
            MenuSpec::new(t("会话", "Session")).entries(session_entries),
            MenuSpec::new(t("编辑", "Edit")).entries([
                MenuEntry::os_action(t("撤销", "Undo"), OsEditAction::Undo),
                MenuEntry::os_action(t("重做", "Redo"), OsEditAction::Redo),
                MenuEntry::Separator,
                MenuEntry::os_action(t("剪切", "Cut"), OsEditAction::Cut),
                MenuEntry::os_action(t("复制", "Copy"), OsEditAction::Copy),
                MenuEntry::os_action(t("粘贴", "Paste"), OsEditAction::Paste),
                MenuEntry::os_action(t("全选", "Select All"), OsEditAction::SelectAll),
            ]),
            MenuSpec::new(t("终端", "Terminal")).entries(terminal_entries),
            MenuSpec::new(t("视图", "View")).entries(view_entries),
            MenuSpec::new(t("窗口", "Window")).entries([
                MenuEntry::action(t("最小化", "Minimize"), MenuCommand::MinimizeWindow),
                MenuEntry::action(t("缩放", "Zoom"), MenuCommand::ZoomWindow),
                MenuEntry::Separator,
                MenuEntry::action(
                    t("切换全屏", "Toggle Full Screen"),
                    MenuCommand::ToggleFullScreen,
                ),
            ]),
            MenuSpec::new(t("帮助", "Help")).entries([
                MenuEntry::action(
                    t("交互式功能导览", "Interactive Guide"),
                    MenuCommand::OpenInteractiveGuide,
                )
                .disabled(modal_blocked),
                MenuEntry::action(t("访问官网", "Visit Website"), MenuCommand::OpenWebsite)
                    .disabled(modal_blocked),
                MenuEntry::action(t("诊断中心", "Diagnostics"), MenuCommand::OpenDiagnostics)
                    .disabled(modal_blocked),
            ]),
        ]
    }

    #[cfg(not(target_os = "macos"))]
    {
        session_entries.extend([
            MenuEntry::Separator,
            MenuEntry::action(t("设置…", "Settings…"), MenuCommand::OpenSettings)
                .disabled(modal_blocked),
            MenuEntry::Separator,
            MenuEntry::action(t("退出 KunTerminal", "Quit KunTerminal"), MenuCommand::Quit),
        ]);
        vec![
            MenuSpec::new(t("会话", "Session")).entries(session_entries),
            MenuSpec::new(t("终端", "Terminal")).entries(terminal_entries),
            MenuSpec::new(t("视图", "View")).entries(view_entries),
            MenuSpec::new(t("帮助", "Help")).entries([
                MenuEntry::action(
                    t("交互式功能导览", "Interactive Guide"),
                    MenuCommand::OpenInteractiveGuide,
                )
                .disabled(modal_blocked),
                MenuEntry::action(t("访问官网", "Visit Website"), MenuCommand::OpenWebsite)
                    .disabled(modal_blocked),
                MenuEntry::action(t("诊断中心", "Diagnostics"), MenuCommand::OpenDiagnostics)
                    .disabled(modal_blocked),
                MenuEntry::action(
                    t("检查更新…", "Check for Updates…"),
                    MenuCommand::CheckUpdates,
                ),
                MenuEntry::Separator,
                MenuEntry::action(
                    t("关于 KunTerminal", "About KunTerminal"),
                    MenuCommand::OpenAbout,
                )
                .disabled(modal_blocked),
            ]),
        ]
    }
}

/// Applies the menus for `state` to the native menu and the global menu state,
/// returning the same menus for the in-window menu bar to render.
pub(crate) fn install_menus(cx: &mut App, state: MenuState) -> Vec<MenuSpec> {
    let menus = build_menus(state);
    cx.set_menus(menus.iter().map(MenuSpec::native_menu).collect::<Vec<_>>());
    if cx.has_global::<GlobalState>() {
        let owned = menus.iter().map(MenuSpec::owned_menu).collect();
        GlobalState::global_mut(cx).set_app_menus(owned);
    }
    menus
}

impl KunTerminalApp {
    pub(super) fn on_new_local_tab(
        &mut self,
        _: &NewLocalTab,
        window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        self.close_about_modal(window, cx);
        self.switch_tab(MainTab::Terminal, window, cx);
        self.terminal_workspace
            .update(cx, |ws, cx| ws.open_new_local_tab(window, cx));
    }

    pub(super) fn on_quick_open(
        &mut self,
        _: &QuickOpen,
        window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        self.toggle_quick_open(window, cx);
    }

    pub(super) fn on_new_window(
        &mut self,
        _: &NewWindow,
        _window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        cx.defer(|cx| crate::open_terminal_window(None, cx));
    }

    pub(super) fn on_open_settings(
        &mut self,
        _: &OpenSettings,
        window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        self.close_about_modal(window, cx);
        if self.quick_open.visible() {
            self.dismiss_quick_open(window, cx);
        }
        self.switch_tab(MainTab::Settings, window, cx);
    }

    pub(crate) fn request_quit(_: &crate::Quit, cx: &mut App) {
        use gpui_kit::component::WindowExt;

        // Root dialogs take focus outside the app view, so route Quit globally.
        let Some(handle) = cx.active_window().or_else(|| cx.windows().into_iter().next()) else {
            cx.quit();
            return;
        };
        cx.defer(move |cx| {
            let _ = handle.update(cx, |_, window, cx| {
                if window.has_active_dialog(cx) {
                    return;
                }
                let view = gpui_kit::base::Root::read(window, cx).view().clone();
                if let Ok(app) = view.downcast::<Self>() {
                    app.update(cx, |app, cx| app.on_quit_request(window, cx));
                }
            });
        });
    }

    fn on_quit_request(
        &mut self,
        window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        let remote_sessions: Vec<_> = self
            .backend
            .list_sessions()
            .into_iter()
            .filter(|s| !s.connection_id.is_empty() && !s.protocol.eq_ignore_ascii_case("local"))
            .collect();
        let prod_count = remote_sessions
            .iter()
            .filter(|s| {
                self.config_info
                    .state
                    .connections
                    .iter()
                    .any(|c| c.id == s.connection_id && c.marks.production)
            })
            .count();
        let transfer_count = self.sftp.transfers.len() + self.sftp.queued.len();
        if remote_sessions.is_empty() && transfer_count == 0 {
            cx.quit();
            return;
        }
        let counts = [
            (t("活跃 SSH 会话", "Active SSH sessions"), remote_sessions.len()),
            (t("其中生产环境", "Production sessions"), prod_count),
            (t("进行中或排队的文件传输", "Active or queued transfers"), transfer_count),
        ];
        let answer = crate::views::confirm::Confirm::new(
            gpui_kit::assets::IconName::Power,
            t("确认退出 KunTerminal？", "Quit KunTerminal?"),
            t("退出将中断以下会话或任务。", "Quitting will interrupt the following sessions or tasks."),
            t("退出", "Quit"),
        )
        .counts(counts.into_iter().filter(|(_, count)| *count > 0))
        .danger()
        .open(window, cx);
        cx.spawn_in(window, async move |_, cx| {
            if answer.await.ok() == Some(true) {
                let _ = cx.update(|_, cx| cx.quit());
            }
        })
        .detach();
    }

    pub(super) fn on_minimize_window(
        &mut self,
        _: &MinimizeWindow,
        window: &mut Window,
        _cx: &mut gpui_kit::Context<Self>,
    ) {
        window.minimize_window();
    }

    pub(super) fn on_zoom_window(
        &mut self,
        _: &ZoomWindow,
        window: &mut Window,
        _cx: &mut gpui_kit::Context<Self>,
    ) {
        window.zoom_window();
    }

    pub(super) fn on_toggle_fullscreen(
        &mut self,
        _: &ToggleFullScreen,
        window: &mut Window,
        _cx: &mut gpui_kit::Context<Self>,
    ) {
        window.toggle_fullscreen();
    }

    pub(super) fn on_close_tab_or_pane(
        &mut self,
        _: &CloseTabOrPane,
        window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        if self.current_tab == MainTab::Terminal {
            self.terminal_workspace
                .update(cx, |ws, cx| ws.close_active_tab_or_pane(window, cx));
        }
    }

    pub(super) fn on_reopen_closed_tab(
        &mut self,
        _: &ReopenClosedTab,
        window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        if self.current_tab == MainTab::Terminal {
            self.terminal_workspace
                .update(cx, |ws, cx| ws.reopen_closed_tab(window, cx));
        }
    }

    fn split_terminal(
        &mut self,
        direction: SplitDirection,
        window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        if self.current_tab != MainTab::Terminal {
            return;
        }
        self.terminal_workspace
            .update(cx, |ws, cx| ws.split_focused_pane(direction, window, cx));
    }

    pub(super) fn on_split_horizontal(
        &mut self,
        _: &SplitHorizontal,
        window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        self.split_terminal(SplitDirection::Horizontal, window, cx);
    }

    pub(super) fn on_split_vertical(
        &mut self,
        _: &SplitVertical,
        window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        self.split_terminal(SplitDirection::Vertical, window, cx);
    }

    pub(super) fn on_focus_prev_pane(
        &mut self,
        _: &FocusPrevPane,
        window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        if self.current_tab != MainTab::Terminal {
            return;
        }
        self.terminal_workspace
            .update(cx, |ws, cx| ws.focus_cycle_pane(-1, window, cx));
    }

    pub(super) fn on_focus_next_pane(
        &mut self,
        _: &FocusNextPane,
        window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        if self.current_tab != MainTab::Terminal {
            return;
        }
        self.terminal_workspace
            .update(cx, |ws, cx| ws.focus_cycle_pane(1, window, cx));
    }

    pub(super) fn on_toggle_zoom_pane(
        &mut self,
        _: &ToggleZoomPane,
        window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        if self.current_tab != MainTab::Terminal {
            return;
        }
        self.terminal_workspace
            .update(cx, |ws, cx| ws.toggle_zoom_focused_pane(window, cx));
    }

    pub(super) fn on_equalize_splits(
        &mut self,
        _: &EqualizeSplits,
        _window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        if self.current_tab != MainTab::Terminal {
            return;
        }
        self.terminal_workspace
            .update(cx, |ws, cx| ws.equalize_active_splits(cx));
    }

    pub(super) fn on_find_in_terminal(
        &mut self,
        _: &FindInTerminal,
        window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        if self.current_tab != MainTab::Terminal {
            return;
        }
        self.terminal_workspace
            .update(cx, |ws, cx| ws.open_terminal_search(window, cx));
    }

    pub(super) fn on_clear_terminal(
        &mut self,
        _: &ClearTerminal,
        window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        if self.current_tab != MainTab::Terminal {
            return;
        }
        self.terminal_workspace
            .update(cx, |ws, cx| ws.clear_focused_terminal(window, cx));
    }

    fn toggle_panel_drawer(
        &mut self,
        drawer: Drawer,
        window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        self.close_about_modal(window, cx);
        if self.current_tab != MainTab::Terminal {
            self.switch_tab(MainTab::Terminal, window, cx);
            self.terminal_workspace
                .update(cx, |ws, cx| ws.open_drawer(drawer, window, cx));
        } else {
            self.terminal_workspace
                .update(cx, |ws, cx| ws.toggle_drawer(drawer, window, cx));
        }
    }

    pub(super) fn on_toggle_forwards(
        &mut self,
        _: &ToggleForwards,
        window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        self.toggle_panel_drawer(Drawer::Forwards, window, cx);
    }

    pub(super) fn on_toggle_history(
        &mut self,
        _: &ToggleHistory,
        window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        self.toggle_panel_drawer(Drawer::History, window, cx);
    }

    pub(super) fn on_toggle_commands(
        &mut self,
        _: &ToggleCommands,
        window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        self.toggle_panel_drawer(Drawer::Commands, window, cx);
    }

    pub(super) fn on_toggle_ai(
        &mut self,
        _: &ToggleAi,
        window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        self.toggle_panel_drawer(Drawer::Ai, window, cx);
    }

    pub(super) fn on_increase_font_size(
        &mut self,
        _: &IncreaseFontSize,
        _: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        if !self.terminal_font_visible() {
            return;
        }
        let next = (self.terminal_workspace.read(cx).font_size().round() as i32 + 1)
            .clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
        self.set_terminal_font_size(next as f32, cx);
        let msg = if next >= MAX_FONT_SIZE {
            if crate::i18n::english() {
                format!("Font size {next} px (max)")
            } else {
                format!("字号 {next} px（最大）")
            }
        } else if crate::i18n::english() {
            format!("Font size {next} px")
        } else {
            format!("字号 {next} px")
        };
        self.show_font_hud(msg, cx);
    }

    pub(super) fn on_decrease_font_size(
        &mut self,
        _: &DecreaseFontSize,
        _: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        if !self.terminal_font_visible() {
            return;
        }
        let next = (self.terminal_workspace.read(cx).font_size().round() as i32 - 1)
            .clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
        self.set_terminal_font_size(next as f32, cx);
        let msg = if next <= MIN_FONT_SIZE {
            if crate::i18n::english() {
                format!("Font size {next} px (min)")
            } else {
                format!("字号 {next} px（最小）")
            }
        } else if crate::i18n::english() {
            format!("Font size {next} px")
        } else {
            format!("字号 {next} px")
        };
        self.show_font_hud(msg, cx);
    }

    pub(super) fn on_reset_font_size(
        &mut self,
        _: &ResetFontSize,
        _: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        if !self.terminal_font_visible() {
            return;
        }
        self.set_terminal_font_size(DEFAULT_FONT_SIZE as f32, cx);
        self.show_font_hud(
            t("已重置为默认字号 14 px", "Reset to default font size 14 px").to_owned(),
            cx,
        );
    }

    pub(super) fn on_check_updates(
        &mut self,
        _: &CheckUpdates,
        _: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        self.open_update_popup(cx);
    }

    pub(super) fn on_open_diagnostics(
        &mut self,
        _: &OpenDiagnostics,
        window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        self.close_about_modal(window, cx);
        self.settings_tab = SettingsTab::Diagnostics;
        self.switch_tab(MainTab::Settings, window, cx);
    }

    pub(super) fn on_open_interactive_guide(
        &mut self,
        _: &OpenInteractiveGuide,
        window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        self.close_about_modal(window, cx);
        self.open_interactive_guide(cx);
    }

    pub(super) fn on_open_website(
        &mut self,
        _: &OpenWebsite,
        window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        self.close_about_modal(window, cx);
        self.open_website(cx);
    }

    pub(super) fn on_open_about(
        &mut self,
        _: &OpenAbout,
        window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        self.open_about_modal(window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::ai_settings::AiProviders;
    use crate::persistence::DesktopRuntime;
    use crate::views::confirm::ConfirmTestExt;
    use gpui_kit::base::{GlobalState, Root};
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{AppContext as _, TestAppContext, size};
    use kun_core::ConfigStore;
    use kun_proto::Connection;

    #[gpui_kit::test]
    fn menus_shortcuts_and_actions_update_app_state(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("config.json"));
        cx.update(|cx| {
            cx.set_global(DesktopRuntime::with_config(store));
            cx.set_global(AiProviders::default());
            gpui_kit::init(cx);
        });
        let mut holder = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| {
                let app = KunTerminalApp::new(None, None, window, cx);
                // Seed the workspace before its startup callback so tests do not spawn a shell.
                let placeholder = Connection {
                    id: "dev".into(),
                    name: "Dev".into(),
                    host: "dev.invalid".into(),
                    username: "tester".into(),
                    ..Default::default()
                };
                app.terminal_workspace.update(cx, |ws, cx| {
                    ws.open_connecting_ssh(placeholder, None, window, cx);
                });
                app
            });
            cx.set_reduce_motion(true);
            holder = Some(view.clone());
            Root::new(view, window, cx)
        });
        let app = holder.unwrap();
        cx.simulate_resize(size(gpui_kit::px(1000.), gpui_kit::px(700.)));

        cx.update(|window, cx| {
            window.render_frame(cx);
            let menus = GlobalState::global(cx).app_menus();
            let counts: Vec<usize> = menus.iter().map(|menu| menu.items.len()).collect();
            #[cfg(target_os = "macos")]
            {
                assert_eq!(menus.len(), 7);
                assert_eq!(menus[0].name, "KunTerminal");
                assert_eq!(menus[1].name, t("会话", "Session"));
                assert_eq!(menus[2].name, t("编辑", "Edit"));
                assert_eq!(menus[3].name, t("终端", "Terminal"));
                assert_eq!(menus[4].name, t("视图", "View"));
                assert_eq!(menus[5].name, t("窗口", "Window"));
                assert_eq!(menus[6].name, t("帮助", "Help"));
                assert_eq!(counts, vec![8, 6, 7, 10, 8, 4, 3]);
                assert_eq!(
                    item_name(&menus[6], 0),
                    t("交互式功能导览", "Interactive Guide")
                );
                assert_eq!(item_name(&menus[6], 1), t("访问官网", "Visit Website"));
                assert!(window.is_action_available(&OpenInteractiveGuide, cx));
                assert!(window.is_action_available(&OpenWebsite, cx));
            }
            #[cfg(not(target_os = "macos"))]
            {
                assert_eq!(menus.len(), 4);
                assert_eq!(menus[0].name, t("会话", "Session"));
                assert_eq!(menus[1].name, t("终端", "Terminal"));
                assert_eq!(menus[2].name, t("视图", "View"));
                assert_eq!(menus[3].name, t("帮助", "Help"));
                assert_eq!(counts, vec![10, 10, 8, 6]);
                assert_eq!(
                    item_name(&menus[3], 0),
                    t("交互式功能导览", "Interactive Guide")
                );
                assert_eq!(item_name(&menus[3], 1), t("访问官网", "Visit Website"));
                assert!(window.is_action_available(&OpenInteractiveGuide, cx));
                assert!(window.is_action_available(&OpenWebsite, cx));
                assert!(!window.find_all("title-bar").is_empty());
            }
        });

        cx.update(|window, cx| {
            window.dispatch_action(Box::new(ToggleAi), cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            assert_eq!(
                app.read(cx).terminal_workspace.read(cx).active_drawer(),
                Some(Drawer::Ai)
            );
            window.dispatch_action(Box::new(ToggleAi), cx);
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert_eq!(
                app.read(cx).terminal_workspace.read(cx).active_drawer(),
                None
            );
        });

        // Shortcut and menu action share the same action handler and show HUD.
        cx.update(|window, cx| {
            assert!(!window.is_action_available(&ResetFontSize, cx));
            let before = app.read(cx).terminal_workspace.read(cx).font_size();
            window.press(keys::FONT_INCREASE, cx);
            window.render_frame(cx);
            assert_eq!(
                app.read(cx).terminal_workspace.read(cx).font_size(),
                before + 1.0
            );
            assert!(window.try_find("font-size-hud").is_some());
            assert!(window.is_action_available(&ResetFontSize, cx));
            window.dispatch_action(Box::new(ResetFontSize), cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.render_frame(cx);
            assert_eq!(app.read(cx).terminal_workspace.read(cx).font_size(), 14.0);
            assert!(window.try_find("font-size-hud").is_some());
            assert!(!window.is_action_available(&ResetFontSize, cx));
        });

        cx.update(|window, cx| {
            window.dispatch_action(Box::new(CheckUpdates), cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.render_frame(cx);
            let app = app.read(cx);
            assert_eq!(app.current_tab, MainTab::Terminal);
            assert!(app.update_popup_open);
            assert!(window.try_find("update-popup-close").is_some());
            window.click("update-popup-close", cx);
        });
        cx.update(|_, cx| {
            assert!(!app.read(cx).update_popup_open);
        });
    }

    fn item_flags(menu: &gpui_kit::OwnedMenu, index: usize) -> (bool, bool) {
        match &menu.items[index] {
            gpui_kit::OwnedMenuItem::Action {
                disabled, checked, ..
            } => (*disabled, *checked),
            _ => panic!("item {index} of {} is not an action", menu.name),
        }
    }

    fn item_name(menu: &gpui_kit::OwnedMenu, index: usize) -> &str {
        match &menu.items[index] {
            gpui_kit::OwnedMenuItem::Action { name, .. } => name.as_str(),
            _ => panic!("item {index} of {} is not an action", menu.name),
        }
    }

    fn session_menu_index() -> usize {
        if cfg!(target_os = "macos") { 1 } else { 0 }
    }

    fn terminal_menu_index() -> usize {
        if cfg!(target_os = "macos") { 3 } else { 1 }
    }

    fn view_menu_index() -> usize {
        if cfg!(target_os = "macos") { 4 } else { 2 }
    }

    fn quit_menu_pos() -> (usize, usize) {
        if cfg!(target_os = "macos") {
            (0, 7)
        } else {
            (0, 9)
        }
    }

    #[gpui_kit::test]
    fn menus_follow_current_page_and_actions_survive_focus_loss(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("config.json"));
        cx.update(|cx| {
            cx.set_global(DesktopRuntime::with_config(store));
            cx.set_global(AiProviders::default());
            gpui_kit::init(cx);
        });
        let mut holder = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| {
                let app = KunTerminalApp::new(None, None, window, cx);
                let placeholder = Connection {
                    id: "dev".into(),
                    name: "Dev".into(),
                    host: "dev.invalid".into(),
                    username: "tester".into(),
                    ..Default::default()
                };
                app.terminal_workspace.update(cx, |ws, cx| {
                    ws.open_connecting_ssh(placeholder, None, window, cx);
                });
                app
            });
            cx.set_reduce_motion(true);
            holder = Some(view.clone());
            Root::new(view, window, cx)
        });
        let app = holder.unwrap();
        cx.simulate_resize(size(gpui_kit::px(1000.), gpui_kit::px(700.)));
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));

        let session_ix = session_menu_index();
        let term_ix = terminal_menu_index();
        let view_ix = view_menu_index();
        let (quit_menu, quit_item) = quit_menu_pos();

        // Terminal page with one open tab at default 14px font size.
        cx.update(|window, cx| {
            assert!(window.is_action_available(&NewLocalTab, cx));
            assert!(window.is_action_available(&SplitHorizontal, cx));
            assert!(window.is_action_available(&ToggleAi, cx));
            assert!(window.is_action_available(&IncreaseFontSize, cx));
            assert!(!window.is_action_available(&ResetFontSize, cx));
            let menus = GlobalState::global(cx).app_menus();
            for (menu, item) in [
                (session_ix, 0),
                (session_ix, 1),
                (session_ix, 2),
                (session_ix, 4),
                (term_ix, 0),
                (term_ix, 1),
                (term_ix, 8),
                (term_ix, 9),
                (view_ix, 0),
                (view_ix, 1),
                (view_ix, 2),
                (view_ix, 3),
                (view_ix, 5),
                (view_ix, 6),
            ] {
                assert!(
                    !item_flags(&menus[menu], item).0,
                    "menu {menu} item {item} should be enabled on the terminal page"
                );
            }
            for item in [3, 4, 5, 6] {
                assert!(
                    item_flags(&menus[term_ix], item).0,
                    "split-only terminal menu item {item} should be disabled for a single pane"
                );
            }
            assert!(
                item_flags(&menus[session_ix], 5).0,
                "reopen needs a closed tab"
            );
            assert!(
                item_flags(&menus[view_ix], 7).0,
                "reset font size disabled at default 14px"
            );
            assert!(!item_flags(&menus[quit_menu], quit_item).0, "Quit enabled");
        });

        cx.update(|window, cx| {
            app.update(cx, |app, cx| app.switch_tab(MainTab::Sftp, window, cx));
            window.render_frame(cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));

        cx.update(|window, cx| {
            // Terminal-only commands and font commands are disabled on SFTP,
            // while drawer commands stay enabled to jump straight to Terminal.
            assert!(window.is_action_available(&NewLocalTab, cx));
            assert!(!window.is_action_available(&SplitHorizontal, cx));
            assert!(!window.is_action_available(&CloseTabOrPane, cx));
            assert!(window.is_action_available(&ToggleAi, cx));
            assert!(!window.is_action_available(&IncreaseFontSize, cx));
            let menus = GlobalState::global(cx).app_menus();
            for item in [0, 1, 3, 4, 5, 6, 8, 9] {
                assert!(
                    item_flags(&menus[term_ix], item).0,
                    "terminal menu item {item} should be disabled on SFTP"
                );
            }
            for item in [0, 1, 2, 3] {
                assert!(
                    !item_flags(&menus[view_ix], item).0,
                    "drawer menu item {item} stays enabled on SFTP"
                );
            }
            for item in [5, 6, 7] {
                assert!(
                    item_flags(&menus[view_ix], item).0,
                    "font menu item {item} should be disabled on SFTP"
                );
            }
            assert!(
                item_flags(&menus[session_ix], 4).0,
                "close tab is terminal-only"
            );
            assert!(
                item_flags(&menus[session_ix], 5).0,
                "reopen is terminal-only"
            );
            // A disabled terminal command does not navigate away from SFTP.
            window.dispatch_action(Box::new(SplitHorizontal), cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            assert_eq!(app.read(cx).current_tab, MainTab::Sftp);
            // OpenAbout shows a centered modal without leaving SFTP, and blocks QuickOpen.
            window.dispatch_action(Box::new(OpenAbout), cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.render_frame(cx);
            assert_eq!(app.read(cx).current_tab, MainTab::Sftp);
            assert!(app.read(cx).about_modal_open);
            assert!(window.try_find("about-modal-card").is_some());
            assert!(!window.is_action_available(&QuickOpen, cx));
            let menus = GlobalState::global(cx).app_menus();
            assert!(
                item_flags(&menus[session_ix], 1).0,
                "QuickOpen disabled while About modal is open"
            );
            window.click("about-modal-copy", cx);
            let copied = cx
                .read_from_clipboard()
                .and_then(|item| item.text())
                .unwrap_or_default();
            assert!(copied.contains("KunTerminal v"));
            window.press("escape", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.render_frame(cx);
            assert!(!app.read(cx).about_modal_open);
            assert!(window.is_action_available(&QuickOpen, cx));
            // Full info & licenses button navigates to Settings -> About.
            window.dispatch_action(Box::new(OpenAbout), cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.render_frame(cx);
            window.click("about-modal-full-settings", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.render_frame(cx);
            let state = app.read(cx);
            assert_eq!(state.current_tab, MainTab::Settings);
            assert_eq!(state.settings_tab, SettingsTab::About);
            let menus = GlobalState::global(cx).app_menus();
            assert!(
                item_flags(&menus[term_ix], 0).0,
                "split disabled on settings"
            );
            assert!(
                item_flags(&menus[view_ix], 5).0,
                "font size disabled on settings"
            );
            assert!(
                item_flags(&menus[session_ix], 4).0,
                "close tab disabled on settings"
            );
            // Cross-page drawer action jumps to Terminal and opens the drawer.
            window.dispatch_action(Box::new(ToggleAi), cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.render_frame(cx);
            assert_eq!(app.read(cx).current_tab, MainTab::Terminal);
            assert_eq!(
                app.read(cx).terminal_workspace.read(cx).active_drawer(),
                Some(Drawer::Ai)
            );
            let menus = GlobalState::global(cx).app_menus();
            assert_eq!(item_flags(&menus[view_ix], 3), (false, true));
            assert_eq!(item_flags(&menus[view_ix], 0), (false, false));
            window.dispatch_action(Box::new(ToggleAi), cx);
        });
        cx.run_until_parked();

        // Pinning the single-pane tab makes CloseTabOrPane unpin it first.
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.terminal_workspace
                    .update(cx, |ws, cx| ws.toggle_active_tab_pin(window, cx));
            });
            window.render_frame(cx);
            window.dispatch_action(Box::new(CloseTabOrPane), cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            assert_eq!(
                app.read(cx).terminal_workspace.read(cx).tab_count(),
                1,
                "first CloseTabOrPane unpins a pinned tab instead of closing it"
            );
            window.render_frame(cx);
            window.dispatch_action(Box::new(CloseTabOrPane), cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.render_frame(cx);
            assert_eq!(app.read(cx).terminal_workspace.read(cx).tab_count(), 0);
            let menus = GlobalState::global(cx).app_menus();
            assert!(
                item_flags(&menus[session_ix], 4).0,
                "close needs an open tab"
            );
            assert!(
                !item_flags(&menus[session_ix], 5).0,
                "reopen after closing a tab"
            );
            assert!(
                item_name(&menus[session_ix], 5).contains("Dev"),
                "reopen label names the closed tab: {}",
                item_name(&menus[session_ix], 5)
            );
            for item in [0, 1, 3, 4, 5, 6, 8, 9] {
                assert!(item_flags(&menus[term_ix], item).0, "terminal item {item}");
            }
            assert!(!item_flags(&menus[view_ix], 0).0, "drawers stay enabled");
            assert!(
                !item_flags(&menus[view_ix], 5).0,
                "font stays on terminal page"
            );
        });

        // OpenSettings jumps straight to Settings.
        cx.update(|window, cx| {
            window.dispatch_action(Box::new(OpenSettings), cx);
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert_eq!(app.read(cx).current_tab, MainTab::Settings);
        });
    }

    #[gpui_kit::test]
    fn quit_prompts_when_transfers_are_queued(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("config.json"));
        cx.update(|cx| {
            cx.set_global(DesktopRuntime::with_config(store));
            cx.set_global(AiProviders::default());
            gpui_kit::init(cx);
        });
        let mut holder = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| {
                let mut app = KunTerminalApp::new(None, None, window, cx);
                // A detached tab prevents startup from launching a real PTY during this test.
                app.terminal_workspace.update(cx, |ws, cx| {
                    ws.open_batch_ssh(&Connection::default(), None, window, cx);
                });
                app.sftp
                    .queued
                    .push_back(crate::app::sftp::TransferJob::dummy("a"));
                app
            });
            cx.set_reduce_motion(true);
            holder = Some(view.clone());
            Root::new(view, window, cx)
        });
        cx.update(|window, cx| {
            cx.on_action(KunTerminalApp::request_quit);
            window.render_frame(cx);
            window.dispatch_action(Box::new(crate::Quit), cx);
        });
        cx.run_until_parked();
        assert!(cx.has_confirm_dialog());
        cx.update(|window, cx| window.dispatch_action(Box::new(crate::Quit), cx));
        cx.run_until_parked();
        assert!(cx.has_confirm_dialog());
        cx.answer_confirm(false);
        cx.run_until_parked();
        assert!(!cx.has_confirm_dialog());
        assert!(holder.is_some());
    }

    #[gpui_kit::test]
    fn diagnostics_action_opens_diagnostics_page(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("config.json"));
        cx.update(|cx| {
            cx.set_global(DesktopRuntime::with_config(store));
            cx.set_global(AiProviders::default());
            gpui_kit::init(cx);
        });
        let mut holder = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| {
                let app = KunTerminalApp::new(None, None, window, cx);
                let placeholder = Connection {
                    id: "dev".into(),
                    name: "Dev".into(),
                    host: "dev.invalid".into(),
                    username: "tester".into(),
                    ..Default::default()
                };
                app.terminal_workspace.update(cx, |ws, cx| {
                    ws.open_connecting_ssh(placeholder, None, window, cx);
                });
                app
            });
            cx.set_reduce_motion(true);
            holder = Some(view.clone());
            Root::new(view, window, cx)
        });
        let app = holder.unwrap();
        cx.simulate_resize(size(gpui_kit::px(1000.), gpui_kit::px(700.)));
        cx.update(|window, cx| {
            window.render_frame(cx);
            window.dispatch_action(Box::new(OpenDiagnostics), cx);
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            let app = app.read(cx);
            assert_eq!(app.current_tab, MainTab::Settings);
            assert_eq!(app.settings_tab, SettingsTab::Diagnostics);
        });
    }

    /// The in-window menu bar only exists on Windows and Linux; macOS uses the
    /// native system menu bar.
    #[cfg(not(target_os = "macos"))]
    #[gpui_kit::test]
    fn title_bar_menu_clicks_enabled_items_and_ignores_disabled_ones(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("config.json"));
        cx.update(|cx| {
            cx.set_global(DesktopRuntime::with_config(store));
            cx.set_global(AiProviders::default());
            gpui_kit::init(cx);
        });
        let mut holder = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| {
                let app = KunTerminalApp::new(None, None, window, cx);
                let placeholder = Connection {
                    id: "dev".into(),
                    name: "Dev".into(),
                    host: "dev.invalid".into(),
                    username: "tester".into(),
                    ..Default::default()
                };
                app.terminal_workspace.update(cx, |ws, cx| {
                    ws.open_connecting_ssh(placeholder, None, window, cx);
                });
                app
            });
            cx.set_reduce_motion(true);
            holder = Some(view.clone());
            Root::new(view, window, cx)
        });
        let app = holder.unwrap();
        cx.simulate_resize(size(gpui_kit::px(1000.), gpui_kit::px(700.)));
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));

        // Open the View menu from the title bar and pick an enabled drawer
        // command: it runs and the popup closes.
        cx.update(|window, cx| window.click(("app-menu", 2usize), cx));
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, cx| {
            assert!(!window.find_all("popup-menu").is_empty(), "View menu opens");
            window.within("popup-menu").click(3usize, cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.render_frame(cx);
            assert_eq!(
                app.read(cx).terminal_workspace.read(cx).active_drawer(),
                Some(Drawer::Ai)
            );
            assert!(
                window.find_all("popup-menu").is_empty(),
                "picking closes the menu"
            );
        });

        // On SFTP, disabled font rows cannot be clicked and leave the menu open.
        cx.update(|window, cx| {
            app.update(cx, |app, cx| app.switch_tab(MainTab::Sftp, window, cx));
            window.render_frame(cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, cx| window.click(("app-menu", 2usize), cx));
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, cx| {
            assert!(!window.find_all("popup-menu").is_empty(), "View menu opens");
            window.within("popup-menu").click(5usize, cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.render_frame(cx);
            assert_eq!(app.read(cx).current_tab, MainTab::Sftp);
            assert!(
                !window.find_all("popup-menu").is_empty(),
                "a disabled row does not close the menu"
            );

            // Clicking the trigger again closes the menu without running anything.
            window.click(("app-menu", 2usize), cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.render_frame(cx);
            assert!(
                window.find_all("popup-menu").is_empty(),
                "trigger toggles the menu"
            );
        });

        // About in the Help menu opens the centered modal without leaving SFTP.
        cx.update(|window, cx| window.click(("app-menu", 3usize), cx));
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, cx| {
            window.within("popup-menu").click(5usize, cx);
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            let app = app.read(cx);
            assert_eq!(app.current_tab, MainTab::Sftp);
            assert!(app.about_modal_open);
        });
    }
}
