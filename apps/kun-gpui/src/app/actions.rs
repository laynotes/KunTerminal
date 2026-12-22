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
        CloseTabOrPane,
        ReopenClosedTab,
        SplitHorizontal,
        SplitVertical,
        FindInTerminal,
        ClearTerminal,
        ToggleForwards,
        ToggleHistory,
        ToggleCommands,
        ToggleAi,
        IncreaseFontSize,
        DecreaseFontSize,
        ResetFontSize,
        CheckUpdates,
        OpenDiagnostics,
        OpenAbout,
    ]
);

const TERMINAL_CONTEXT: &str = "TerminalView";

#[cfg(target_os = "macos")]
mod keys {
    pub const NEW_TAB: &str = "cmd-t";
    pub const QUICK_OPEN: &str = "cmd-p";
    pub const CLOSE_TAB: &str = "cmd-w";
    pub const REOPEN_TAB: &str = "cmd-shift-t";
    pub const SPLIT_HORIZONTAL: &str = "cmd-d";
    pub const SPLIT_VERTICAL: &str = "cmd-shift-d";
    pub const FIND: &str = "cmd-f";
    pub const CLEAR: &str = "cmd-k";
    pub const FONT_INCREASE: &str = "cmd-=";
    pub const FONT_DECREASE: &str = "cmd--";
    pub const FONT_RESET: &str = "cmd-0";
    pub const QUIT: &str = "cmd-q";
}

#[cfg(not(target_os = "macos"))]
mod keys {
    pub const NEW_TAB: &str = "ctrl-t";
    pub const QUICK_OPEN: &str = "ctrl-p";
    pub const CLOSE_TAB: &str = "ctrl-w";
    pub const REOPEN_TAB: &str = "ctrl-shift-t";
    pub const SPLIT_HORIZONTAL: &str = "ctrl-shift-d";
    pub const SPLIT_VERTICAL: &str = "ctrl-shift-e";
    pub const FIND: &str = "ctrl-f";
    pub const CLEAR: &str = "ctrl-shift-k";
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

    /// Chord overridden in config, normalized for the host OS, when it differs
    /// from the platform default.
    pub(crate) fn override_chord(
        &self,
        overrides: &BTreeMap<String, String>,
        os: OperatingSystem,
    ) -> Option<String> {
        let chord = valid_chord(overrides.get(self.id)?, os)?;
        (chord != self.default_chord).then_some(chord)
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
        .unwrap_or_else(|| def.default_chord.to_owned())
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
            .unwrap_or_else(|| def.default_chord.to_owned());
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
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct MenuState {
    pub(crate) terminal_page: bool,
    pub(crate) has_terminal_tab: bool,
    pub(crate) can_reopen_tab: bool,
    pub(crate) terminal_font: bool,
    pub(crate) drawer: Option<Drawer>,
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
    CloseTabOrPane,
    ReopenClosedTab,
    SplitHorizontal,
    SplitVertical,
    FindInTerminal,
    ClearTerminal,
    ToggleForwards,
    ToggleHistory,
    ToggleCommands,
    ToggleAi,
    IncreaseFontSize,
    DecreaseFontSize,
    ResetFontSize,
    CheckUpdates,
    OpenDiagnostics,
    OpenAbout,
    Quit,
}

impl MenuCommand {
    pub(crate) fn boxed(self) -> Box<dyn Action> {
        match self {
            Self::NewLocalTab => Box::new(NewLocalTab),
            Self::QuickOpen => Box::new(QuickOpen),
            Self::CloseTabOrPane => Box::new(CloseTabOrPane),
            Self::ReopenClosedTab => Box::new(ReopenClosedTab),
            Self::SplitHorizontal => Box::new(SplitHorizontal),
            Self::SplitVertical => Box::new(SplitVertical),
            Self::FindInTerminal => Box::new(FindInTerminal),
            Self::ClearTerminal => Box::new(ClearTerminal),
            Self::ToggleForwards => Box::new(ToggleForwards),
            Self::ToggleHistory => Box::new(ToggleHistory),
            Self::ToggleCommands => Box::new(ToggleCommands),
            Self::ToggleAi => Box::new(ToggleAi),
            Self::IncreaseFontSize => Box::new(IncreaseFontSize),
            Self::DecreaseFontSize => Box::new(DecreaseFontSize),
            Self::ResetFontSize => Box::new(ResetFontSize),
            Self::CheckUpdates => Box::new(CheckUpdates),
            Self::OpenDiagnostics => Box::new(OpenDiagnostics),
            Self::OpenAbout => Box::new(OpenAbout),
            Self::Quit => Box::new(crate::Quit),
        }
    }

    fn native_item(self, label: SharedString, disabled: bool, checked: bool) -> MenuItem {
        let item = match self {
            Self::NewLocalTab => MenuItem::action(label, NewLocalTab),
            Self::QuickOpen => MenuItem::action(label, QuickOpen),
            Self::CloseTabOrPane => MenuItem::action(label, CloseTabOrPane),
            Self::ReopenClosedTab => MenuItem::action(label, ReopenClosedTab),
            Self::SplitHorizontal => MenuItem::action(label, SplitHorizontal),
            Self::SplitVertical => MenuItem::action(label, SplitVertical),
            Self::FindInTerminal => MenuItem::action(label, FindInTerminal),
            Self::ClearTerminal => MenuItem::action(label, ClearTerminal),
            Self::ToggleForwards => MenuItem::action(label, ToggleForwards),
            Self::ToggleHistory => MenuItem::action(label, ToggleHistory),
            Self::ToggleCommands => MenuItem::action(label, ToggleCommands),
            Self::ToggleAi => MenuItem::action(label, ToggleAi),
            Self::IncreaseFontSize => MenuItem::action(label, IncreaseFontSize),
            Self::DecreaseFontSize => MenuItem::action(label, DecreaseFontSize),
            Self::ResetFontSize => MenuItem::action(label, ResetFontSize),
            Self::CheckUpdates => MenuItem::action(label, CheckUpdates),
            Self::OpenDiagnostics => MenuItem::action(label, OpenDiagnostics),
            Self::OpenAbout => MenuItem::action(label, OpenAbout),
            Self::Quit => MenuItem::action(label, crate::Quit),
        };
        item.disabled(disabled).checked(checked)
    }
}

/// One entry of a title-bar menu.
#[derive(Clone, Debug)]
pub(crate) enum MenuEntry {
    Separator,
    Action {
        label: SharedString,
        command: MenuCommand,
        disabled: bool,
        checked: bool,
    },
}

impl MenuEntry {
    fn action(label: &'static str, command: MenuCommand) -> Self {
        Self::Action {
            label: label.into(),
            command,
            disabled: false,
            checked: false,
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
#[derive(Clone, Debug)]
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
        }))
    }

    fn owned_menu(&self) -> OwnedMenu {
        OwnedMenu {
            name: self.name.clone(),
            items: self
                .entries
                .iter()
                .map(|entry| match entry {
                    MenuEntry::Separator => OwnedMenuItem::Separator,
                    MenuEntry::Action {
                        label,
                        command,
                        disabled,
                        checked,
                    } => OwnedMenuItem::Action {
                        name: label.to_string(),
                        action: command.boxed(),
                        os_action: None,
                        checked: *checked,
                        disabled: *disabled,
                    },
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

    // Every platform shares the same five top-level menus: Session / Terminal
    // / View / Help / About. macOS renders them in the system-native menu bar,
    // Windows and Linux render them inside the in-window title bar.
    let first_entries = vec![
        MenuEntry::action(
            t("新建本地终端标签", "New Local Terminal Tab"),
            MenuCommand::NewLocalTab,
        ),
        MenuEntry::action(t("快速连接…", "Quick Connect…"), MenuCommand::QuickOpen),
        MenuEntry::Separator,
        MenuEntry::action(
            t("关闭标签或窗格", "Close Tab or Pane"),
            MenuCommand::CloseTabOrPane,
        )
        .disabled(!terminal_ready),
        MenuEntry::action(
            t("重新打开关闭的标签", "Reopen Closed Tab"),
            MenuCommand::ReopenClosedTab,
        )
        .disabled(!terminal_page || !state.can_reopen_tab),
    ];

    let view_entries = vec![
        MenuEntry::action(
            t("端口转发", "Port Forwarding"),
            MenuCommand::ToggleForwards,
        )
        .disabled(!terminal_page)
        .checked(drawer_open(Drawer::Forwards)),
        MenuEntry::action(t("命令历史", "Command History"), MenuCommand::ToggleHistory)
            .disabled(!terminal_page)
            .checked(drawer_open(Drawer::History)),
        MenuEntry::action(t("快捷命令", "Quick Commands"), MenuCommand::ToggleCommands)
            .disabled(!terminal_page)
            .checked(drawer_open(Drawer::Commands)),
        MenuEntry::action(t("AI 助手", "AI Copilot"), MenuCommand::ToggleAi)
            .disabled(!terminal_page)
            .checked(drawer_open(Drawer::Ai)),
        MenuEntry::Separator,
        MenuEntry::action(
            t("放大字号", "Increase Font Size"),
            MenuCommand::IncreaseFontSize,
        )
        .disabled(!state.terminal_font),
        MenuEntry::action(
            t("缩小字号", "Decrease Font Size"),
            MenuCommand::DecreaseFontSize,
        )
        .disabled(!state.terminal_font),
        MenuEntry::action(t("重置字号", "Reset Font Size"), MenuCommand::ResetFontSize)
            .disabled(!state.terminal_font),
    ];

    let help_menu = MenuSpec::new(t("帮助", "Help")).entries([
        MenuEntry::action(
            t("检查更新", "Check for Updates"),
            MenuCommand::CheckUpdates,
        ),
        MenuEntry::action(t("诊断中心", "Diagnostics"), MenuCommand::OpenDiagnostics),
    ]);
    let about_menu = MenuSpec::new(t("关于", "About")).entries([
        MenuEntry::action(
            t("关于 KunTerminal", "About KunTerminal"),
            MenuCommand::OpenAbout,
        ),
        MenuEntry::Separator,
        MenuEntry::action(t("退出 KunTerminal", "Quit KunTerminal"), MenuCommand::Quit),
    ]);

    vec![
        MenuSpec::new(t("会话", "Session")).entries(first_entries),
        MenuSpec::new(t("终端", "Terminal")).entries([
            MenuEntry::action(
                t("左右分屏", "Split Left/Right"),
                MenuCommand::SplitHorizontal,
            )
            .disabled(!terminal_ready),
            MenuEntry::action(t("上下分屏", "Split Up/Down"), MenuCommand::SplitVertical)
                .disabled(!terminal_ready),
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
        ]),
        MenuSpec::new(t("视图", "View")).entries(view_entries),
        help_menu,
        about_menu,
    ]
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
        _: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        if self.current_tab != MainTab::Terminal {
            return;
        }
        self.terminal_workspace
            .update(cx, |ws, cx| ws.clear_focused_terminal(cx));
    }

    fn toggle_panel_drawer(
        &mut self,
        drawer: Drawer,
        window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        if self.current_tab != MainTab::Terminal {
            return;
        }
        self.terminal_workspace
            .update(cx, |ws, cx| ws.toggle_drawer(drawer, window, cx));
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
        let size = self.terminal_workspace.read(cx).font_size();
        self.set_terminal_font_size(size + 1.0, cx);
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
        let size = self.terminal_workspace.read(cx).font_size();
        self.set_terminal_font_size(size - 1.0, cx);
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
        self.set_terminal_font_size(14.0, cx);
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
        self.settings_tab = SettingsTab::Diagnostics;
        self.switch_tab(MainTab::Settings, window, cx);
    }

    pub(super) fn on_open_about(
        &mut self,
        _: &OpenAbout,
        window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        self.settings_tab = SettingsTab::About;
        self.switch_tab(MainTab::Settings, window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::ai_settings::AiProviders;
    use crate::persistence::DesktopRuntime;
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
            assert_eq!(menus[1].name, t("终端", "Terminal"));
            assert_eq!(menus[2].name, t("视图", "View"));
            assert_eq!(menus[3].name, t("帮助", "Help"));
            let counts: Vec<usize> = menus.iter().map(|menu| menu.items.len()).collect();
            // Every platform shares Session / Terminal / View / Help / About.
            assert_eq!(menus.len(), 5);
            assert_eq!(menus[0].name, t("会话", "Session"));
            assert_eq!(menus[4].name, t("关于", "About"));
            assert_eq!(counts, vec![5, 5, 8, 2, 3]);
            #[cfg(not(target_os = "macos"))]
            assert!(!window.find_all("title-bar").is_empty());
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

        // Shortcut and menu action share the same action handler.
        cx.update(|window, cx| {
            let before = app.read(cx).terminal_workspace.read(cx).font_size();
            window.press(keys::FONT_INCREASE, cx);
            assert_eq!(
                app.read(cx).terminal_workspace.read(cx).font_size(),
                before + 1.0
            );
            window.dispatch_action(Box::new(ResetFontSize), cx);
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert_eq!(app.read(cx).terminal_workspace.read(cx).font_size(), 14.0);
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

    /// Action rows in the last top-level menu (About): About and Quit.
    fn tail_action_indices() -> &'static [usize] {
        &[0, 2]
    }

    /// Index of the last top-level menu (About).
    fn tail_menu_index() -> usize {
        4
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

        // Terminal page with one open tab: terminal commands, drawers and font
        // commands are enabled; reopening is disabled until a tab was closed.
        cx.update(|window, cx| {
            assert!(window.is_action_available(&NewLocalTab, cx));
            assert!(window.is_action_available(&SplitHorizontal, cx));
            assert!(window.is_action_available(&ToggleAi, cx));
            assert!(window.is_action_available(&IncreaseFontSize, cx));
            let menus = GlobalState::global(cx).app_menus();
            assert_eq!(menus.len(), 5);
            for (menu, item) in [
                (1, 0),
                (1, 1),
                (1, 3),
                (1, 4),
                (0, 3),
                (2, 0),
                (2, 1),
                (2, 2),
                (2, 3),
                (2, 5),
                (2, 6),
                (2, 7),
            ] {
                assert!(
                    !item_flags(&menus[menu], item).0,
                    "menu {menu} item {item} should be enabled on the terminal page"
                );
            }
            assert!(item_flags(&menus[0], 4).0, "reopen needs a closed tab");
            for item in [0, 1] {
                assert!(!item_flags(&menus[0], item).0);
            }
            assert!(!item_flags(&menus[4], 2).0, "About keeps Quit");
            for item in tail_action_indices() {
                assert!(!item_flags(&menus[tail_menu_index()], *item).0);
            }
            assert!(
                !item_flags(&menus[tail_menu_index()], 0).0,
                "the About menu entry stays enabled"
            );
        });

        cx.update(|window, cx| {
            app.update(cx, |app, cx| app.switch_tab(MainTab::Sftp, window, cx));
            window.render_frame(cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));

        cx.update(|window, cx| {
            // Native macOS menus use action availability for enabled state.
            assert!(window.is_action_available(&NewLocalTab, cx));
            assert!(!window.is_action_available(&SplitHorizontal, cx));
            assert!(!window.is_action_available(&CloseTabOrPane, cx));
            assert!(!window.is_action_available(&ToggleAi, cx));
            assert!(!window.is_action_available(&IncreaseFontSize, cx));
            let menus = GlobalState::global(cx).app_menus();
            // Terminal-only commands, terminal drawers and font commands are
            // disabled on the SFTP page.
            for item in [0, 1, 3, 4] {
                assert!(
                    item_flags(&menus[1], item).0,
                    "terminal menu item {item} should be disabled on SFTP"
                );
            }
            for item in [0, 1, 2, 3, 5, 6, 7] {
                assert!(
                    item_flags(&menus[2], item).0,
                    "view menu item {item} should be disabled on SFTP"
                );
            }
            assert!(item_flags(&menus[0], 3).0, "close tab is terminal-only");
            assert!(item_flags(&menus[0], 4).0, "reopen is terminal-only");
            for item in [0, 1] {
                assert!(
                    !item_flags(&menus[0], item).0,
                    "session menu item {item} should stay enabled"
                );
            }
            assert!(!item_flags(&menus[4], 2).0, "Quit stays enabled in About");
            for item in tail_action_indices() {
                assert!(!item_flags(&menus[tail_menu_index()], *item).0);
            }
            // A disabled terminal command does not navigate away from SFTP.
            window.dispatch_action(Box::new(SplitHorizontal), cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            assert_eq!(app.read(cx).current_tab, MainTab::Sftp);
            // An enabled menu command still runs on a page without its own
            // focused input (the regression behind unclickable menu items).
            window.dispatch_action(Box::new(OpenAbout), cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.render_frame(cx);
            let state = app.read(cx);
            assert_eq!(state.current_tab, MainTab::Settings);
            assert_eq!(state.settings_tab, SettingsTab::About);
            let menus = GlobalState::global(cx).app_menus();
            assert!(item_flags(&menus[1], 0).0, "split disabled on settings");
            assert!(item_flags(&menus[2], 5).0, "font size disabled on settings");
            assert!(item_flags(&menus[0], 3).0, "close tab disabled on settings");
        });

        // Back on the terminal page: drawers are enabled and show their open state.
        cx.update(|window, cx| {
            app.update(cx, |app, cx| app.switch_tab(MainTab::Terminal, window, cx));
            window.render_frame(cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.dispatch_action(Box::new(ToggleAi), cx));
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.render_frame(cx);
            let menus = GlobalState::global(cx).app_menus();
            assert_eq!(item_flags(&menus[2], 3), (false, true));
            assert_eq!(item_flags(&menus[2], 0), (false, false));
            window.dispatch_action(Box::new(ToggleAi), cx);
        });
        cx.run_until_parked();

        // Closing the last tab disables tab-specific commands and enables reopen.
        cx.update(|window, cx| {
            window.render_frame(cx);
            window.dispatch_action(Box::new(CloseTabOrPane), cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.render_frame(cx);
            assert_eq!(app.read(cx).terminal_workspace.read(cx).tab_count(), 0);
            let menus = GlobalState::global(cx).app_menus();
            assert!(item_flags(&menus[0], 3).0, "close needs an open tab");
            assert!(!item_flags(&menus[0], 4).0, "reopen after closing a tab");
            for item in [0, 1, 3, 4] {
                assert!(item_flags(&menus[1], item).0, "terminal item {item}");
            }
            assert!(!item_flags(&menus[2], 0).0, "drawers stay on terminal page");
            assert!(!item_flags(&menus[2], 5).0, "font stays on terminal page");
        });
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

        // On a page where terminal commands do not apply, the disabled row
        // cannot be clicked and leaves the menu open.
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
            window.within("popup-menu").click(0usize, cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.render_frame(cx);
            assert_eq!(app.read(cx).current_tab, MainTab::Sftp);
            assert_eq!(
                app.read(cx).terminal_workspace.read(cx).active_drawer(),
                Some(Drawer::Ai),
                "a disabled command does not toggle the drawer"
            );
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

        // An always-enabled About command still works from a page with no
        // focused input of its own.
        cx.update(|window, cx| window.click(("app-menu", 4usize), cx));
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, cx| {
            window.within("popup-menu").click(0usize, cx);
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            let app = app.read(cx);
            assert_eq!(app.current_tab, MainTab::Settings);
            assert_eq!(app.settings_tab, SettingsTab::About);
        });
    }
}
