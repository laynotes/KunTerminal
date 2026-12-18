//! Application menu actions shared by the title-bar menus and keyboard shortcuts.

use gpui_kit::base::GlobalState;
use gpui_kit::{App, KeyBinding, Menu, MenuItem, Window};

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
}

struct ShortcutsBound;

impl gpui_kit::Global for ShortcutsBound {}

pub(crate) fn bind_keys(cx: &mut App) {
    if cx.has_global::<ShortcutsBound>() {
        return;
    }
    cx.set_global(ShortcutsBound);
    cx.bind_keys([
        KeyBinding::new(keys::NEW_TAB, NewLocalTab, None),
        KeyBinding::new(keys::QUICK_OPEN, QuickOpen, None),
        KeyBinding::new(keys::CLOSE_TAB, CloseTabOrPane, Some(TERMINAL_CONTEXT)),
        KeyBinding::new(keys::REOPEN_TAB, ReopenClosedTab, Some(TERMINAL_CONTEXT)),
        KeyBinding::new(
            keys::SPLIT_HORIZONTAL,
            SplitHorizontal,
            Some(TERMINAL_CONTEXT),
        ),
        KeyBinding::new(keys::SPLIT_VERTICAL, SplitVertical, Some(TERMINAL_CONTEXT)),
        KeyBinding::new(keys::FIND, FindInTerminal, Some(TERMINAL_CONTEXT)),
        KeyBinding::new(keys::CLEAR, ClearTerminal, Some(TERMINAL_CONTEXT)),
        KeyBinding::new(
            keys::FONT_INCREASE,
            IncreaseFontSize,
            Some(TERMINAL_CONTEXT),
        ),
        KeyBinding::new(
            keys::FONT_DECREASE,
            DecreaseFontSize,
            Some(TERMINAL_CONTEXT),
        ),
        KeyBinding::new(keys::FONT_RESET, ResetFontSize, Some(TERMINAL_CONTEXT)),
    ]);
}

fn t(zh: &'static str, en: &'static str) -> &'static str {
    if crate::i18n::english() { en } else { zh }
}

fn build_menus() -> Vec<Menu> {
    vec![
        Menu::new(t("文件", "File")).items([
            MenuItem::action(t("新建本地终端标签", "New Local Terminal Tab"), NewLocalTab),
            MenuItem::action(t("快速连接…", "Quick Connect…"), QuickOpen),
            MenuItem::separator(),
            MenuItem::action(t("关闭标签或窗格", "Close Tab or Pane"), CloseTabOrPane),
            MenuItem::action(
                t("重新打开关闭的标签", "Reopen Closed Tab"),
                ReopenClosedTab,
            ),
            MenuItem::separator(),
            MenuItem::action(t("退出", "Quit"), crate::Quit),
        ]),
        Menu::new(t("终端", "Terminal")).items([
            MenuItem::action(t("左右分屏", "Split Left/Right"), SplitHorizontal),
            MenuItem::action(t("上下分屏", "Split Up/Down"), SplitVertical),
            MenuItem::separator(),
            MenuItem::action(t("终端搜索", "Find in Terminal"), FindInTerminal),
            MenuItem::action(t("清空终端缓冲区", "Clear Terminal Buffer"), ClearTerminal),
        ]),
        Menu::new(t("视图", "View")).items([
            MenuItem::action(t("端口转发", "Port Forwarding"), ToggleForwards),
            MenuItem::action(t("命令历史", "Command History"), ToggleHistory),
            MenuItem::action(t("快捷命令", "Quick Commands"), ToggleCommands),
            MenuItem::action(t("AI 助手", "AI Copilot"), ToggleAi),
            MenuItem::separator(),
            MenuItem::action(t("放大字号", "Increase Font Size"), IncreaseFontSize),
            MenuItem::action(t("缩小字号", "Decrease Font Size"), DecreaseFontSize),
            MenuItem::action(t("重置字号", "Reset Font Size"), ResetFontSize),
        ]),
        Menu::new(t("帮助", "Help")).items([
            MenuItem::action(t("检查更新", "Check for Updates"), CheckUpdates),
            MenuItem::action(t("诊断中心", "Diagnostics"), OpenDiagnostics),
        ]),
    ]
}

pub(crate) fn install_menus(cx: &mut App) {
    cx.set_menus(build_menus());
    if cx.has_global::<GlobalState>() {
        let owned = build_menus().into_iter().map(Menu::owned).collect();
        GlobalState::global_mut(cx).set_app_menus(owned);
    }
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
        self.switch_tab(MainTab::Terminal, window, cx);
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
        self.switch_tab(MainTab::Terminal, window, cx);
        self.terminal_workspace
            .update(cx, |ws, cx| ws.open_terminal_search(window, cx));
    }

    pub(super) fn on_clear_terminal(
        &mut self,
        _: &ClearTerminal,
        window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        self.switch_tab(MainTab::Terminal, window, cx);
        self.terminal_workspace
            .update(cx, |ws, cx| ws.clear_focused_terminal(cx));
    }

    fn toggle_panel_drawer(
        &mut self,
        drawer: Drawer,
        window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        self.switch_tab(MainTab::Terminal, window, cx);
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
        let size = self.terminal_workspace.read(cx).font_size();
        self.set_terminal_font_size(size + 1.0, cx);
    }

    pub(super) fn on_decrease_font_size(
        &mut self,
        _: &DecreaseFontSize,
        _: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        let size = self.terminal_workspace.read(cx).font_size();
        self.set_terminal_font_size(size - 1.0, cx);
    }

    pub(super) fn on_reset_font_size(
        &mut self,
        _: &ResetFontSize,
        _: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        self.set_terminal_font_size(14.0, cx);
    }

    pub(super) fn on_check_updates(
        &mut self,
        _: &CheckUpdates,
        window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        self.settings_tab = SettingsTab::About;
        self.switch_tab(MainTab::Settings, window, cx);
        crate::app::updates::check_now(cx);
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
            assert_eq!(menus.len(), 4);
            assert_eq!(menus[0].name, t("文件", "File"));
            assert_eq!(menus[1].name, t("终端", "Terminal"));
            assert_eq!(menus[2].name, t("视图", "View"));
            assert_eq!(menus[3].name, t("帮助", "Help"));
            let counts: Vec<usize> = menus.iter().map(|menu| menu.items.len()).collect();
            assert_eq!(counts, vec![7, 5, 8, 2]);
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
        cx.update(|_, cx| {
            let app = app.read(cx);
            assert_eq!(app.current_tab, MainTab::Settings);
            assert_eq!(app.settings_tab, SettingsTab::About);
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
}
