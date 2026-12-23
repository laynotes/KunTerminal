//! Rebinding UI and state for the keyboard shortcuts shown in Settings.

use std::collections::BTreeMap;

use gpui_kit::assets::IconName;
use gpui_kit::component::{Disableable as _, Selectable as _, WindowExt as _};
use gpui_kit::{
    AnyElement, App, Context, FontWeight, Keystroke, KeystrokeEvent, OperatingSystem, SharedString,
    Subscription, WeakEntity, Window, div, prelude::*, px,
};
use kun_proto::Settings;

use super::KunTerminalApp;
use super::actions::{self, SHORTCUTS, ShortcutDef, ShortcutGroup};
use crate::theme::KunTheme;
use crate::views::controls::{compact_button, icon_button};

fn t(zh: &'static str, en: &'static str) -> &'static str {
    if crate::i18n::english() { en } else { zh }
}

pub(crate) struct ShortcutsUi {
    recording: Option<&'static str>,
    error: Option<String>,
    /// Captures chords ahead of key bindings while a shortcut is being recorded.
    _interceptor: Subscription,
}

impl ShortcutsUi {
    pub(crate) fn new(cx: &mut Context<KunTerminalApp>) -> Self {
        let entity = cx.entity().downgrade();
        let interceptor = cx.intercept_keystrokes(move |event: &KeystrokeEvent, window, cx| {
            let Some(app) = entity.upgrade() else {
                return;
            };
            if app.read(cx).preferences.shortcuts.recording.is_none() {
                return;
            }
            cx.stop_propagation();
            let keystroke = event.keystroke.clone();
            let _ = app.update(cx, |this, cx| {
                this.on_shortcut_capture_key(&keystroke, window, cx)
            });
        });
        Self {
            recording: None,
            error: None,
            _interceptor: interceptor,
        }
    }

    /// Drops any in-progress capture, e.g. when leaving the page.
    pub(crate) fn cancel(&mut self) {
        self.recording = None;
        self.error = None;
    }

    pub(crate) fn render(
        &self,
        theme: &KunTheme,
        settings: &Settings,
        app: WeakEntity<KunTerminalApp>,
        cx: &App,
    ) -> AnyElement {
        let os = cx.platform_info().os;
        let overrides = &settings.keybindings;
        let any_custom = SHORTCUTS
            .iter()
            .any(|def| def.override_chord(overrides, os).is_some());
        let reset_all = {
            let app = app.clone();
            compact_button("shortcuts-reset-all", t("全部恢复默认", "Reset all"))
                .outline()
                .disabled(!any_custom)
                .on_click(move |_, window, cx| {
                    if let Some(app) = app.upgrade() {
                        let _ = app.update(cx, |this, cx| this.reset_all_shortcuts(window, cx));
                    }
                })
        };
        let error = self.error.as_ref().map(|message| {
            div()
                .px(px(10.0))
                .py(px(7.0))
                .rounded(px(6.0))
                .bg(theme.danger_soft)
                .text_color(theme.error_text())
                .text_xs()
                .child(message.clone())
        });
        let cards: Vec<AnyElement> = ShortcutGroup::ALL
            .into_iter()
            .map(|group| {
                let rows = SHORTCUTS
                    .iter()
                    .filter(|def| def.group == group)
                    .map(|def| self.render_row(def, theme, overrides, os, app.clone()))
                    .collect();
                section(theme, group.label(), rows)
            })
            .collect();
        div()
            .id("shortcuts-panel")
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                div()
                    .p(px(16.0))
                    .rounded(px(8.0))
                    .bg(theme.surface)
                    .border_1()
                    .border_color(theme.line)
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme.text)
                                    .child(t("键盘快捷键", "Keyboard shortcuts")),
                            )
                            .child(reset_all),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.secondary_text())
                            .child(t(
                                "点击快捷键后按下新的组合键即可修改，立即生效；按 Esc 取消。",
                                "Click a shortcut and press the new combination to rebind it. Changes apply immediately; press Esc to cancel.",
                            )),
                    )
                    .when_some(error, |el, error| el.child(error)),
            )
            .children(cards)
            .into_any_element()
    }

    fn render_row(
        &self,
        def: &'static ShortcutDef,
        theme: &KunTheme,
        overrides: &BTreeMap<String, String>,
        os: OperatingSystem,
        app: WeakEntity<KunTerminalApp>,
    ) -> AnyElement {
        let recording = self.recording == Some(def.id);
        let chord = actions::current_chord(def, overrides, os);
        let customized = def.override_chord(overrides, os).is_some();
        let label = if recording {
            t("按下新快捷键…", "Press new shortcut…").to_owned()
        } else {
            actions::format_shortcut(&chord, os)
        };
        let id = def.id;
        let recorder_app = app.clone();
        let recorder = compact_button(SharedString::from(format!("shortcut-recorder-{id}")), label)
            .outline()
            .selected(recording)
            .when(recording, |button| {
                button
                    .border_color(theme.primary)
                    .text_color(theme.accent_text())
            })
            .on_click(move |_, window, cx| {
                if let Some(app) = recorder_app.upgrade() {
                    let _ = app.update(cx, |this, cx| this.begin_shortcut_capture(id, window, cx));
                }
            });
        let reset = customized.then(|| {
            let reset_app = app;
            icon_button(
                SharedString::from(format!("shortcut-reset-{id}")),
                IconName::RotateCcw,
                t("恢复默认", "Reset to default"),
            )
            .on_click(move |_, window, cx| {
                if let Some(app) = reset_app.upgrade() {
                    let _ = app.update(cx, |this, cx| this.reset_shortcut(id, window, cx));
                }
            })
        });
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .py(px(7.0))
            .child(
                div()
                    .min_w(px(0.0))
                    .flex_1()
                    .text_xs()
                    .text_color(theme.text)
                    .child(def.label()),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(recorder)
                    .when_some(reset, |el, reset| el.child(reset)),
            )
            .into_any_element()
    }
}

fn section(theme: &KunTheme, title: &'static str, rows: Vec<AnyElement>) -> AnyElement {
    div()
        .p(px(16.0))
        .rounded(px(8.0))
        .bg(theme.surface)
        .border_1()
        .border_color(theme.line)
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(
            div()
                .pb(px(6.0))
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.secondary_text())
                .child(title),
        )
        .children(rows)
        .into_any_element()
}

fn is_modifier_key(key: &str) -> bool {
    matches!(
        key,
        "control" | "shift" | "alt" | "platform" | "cmd" | "super" | "win" | "meta" | "fn"
    )
}

impl KunTerminalApp {
    pub(crate) fn set_auto_apply_aliases(
        &mut self,
        enabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if enabled == crate::persistence::auto_apply_aliases(cx) {
            return;
        }
        let mut settings = self.config_info.state.settings.clone();
        settings.auto_apply_aliases = enabled;
        if self.save_preferences(settings, &["autoApplyAliases"], cx) {
            cx.set_global(crate::persistence::AutoApplyAliases(enabled));
        } else if let Some(error) = self.preferences.error.as_deref() {
            window.push_notification(
                crate::views::controls::error_notification(crate::i18n::error(error), cx),
                cx,
            );
        }
    }

    pub(crate) fn begin_shortcut_capture(
        &mut self,
        id: &'static str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if actions::shortcut_def(id).is_none() {
            return;
        }
        if self.preferences.shortcuts.recording == Some(id) {
            self.preferences.shortcuts.cancel();
        } else {
            self.preferences.shortcuts.error = None;
            self.preferences.shortcuts.recording = Some(id);
        }
        cx.notify();
    }

    pub(crate) fn on_shortcut_capture_key(
        &mut self,
        keystroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.preferences.shortcuts.recording else {
            return;
        };
        window.prevent_default();
        let os = cx.platform_info().os;
        if is_modifier_key(&keystroke.key) {
            return;
        }
        if keystroke.key.eq_ignore_ascii_case("escape")
            && keystroke.modifiers.number_of_modifiers() == 0
        {
            self.preferences.shortcuts.cancel();
            cx.notify();
            return;
        }
        let Some(chord) = actions::valid_chord(&keystroke.unparse(os), os) else {
            self.preferences.shortcuts.error = Some(t(
                "新快捷键需要包含 Ctrl / Alt / Win / ⌘ 等修饰键（功能键除外）。",
                "New shortcuts need a modifier such as Ctrl / Alt / Win / ⌘ (function keys excepted).",
            ).to_owned());
            cx.notify();
            return;
        };
        let Some(def) = actions::shortcut_def(id) else {
            return;
        };
        if !def.accepts_chord(&chord, os) {
            self.preferences.shortcuts.error = Some(t(
                "请保留终端的中断、复制和粘贴快捷键，选择其他组合键。",
                "Choose a different shortcut to keep terminal interrupt, copy and paste available.",
            ).to_owned());
            cx.notify();
            return;
        }
        let overrides = &self.config_info.state.settings.keybindings;
        for other in SHORTCUTS {
            if other.id == id {
                continue;
            }
            if actions::current_chord(other, overrides, os) == chord {
                self.preferences.shortcuts.error = Some(if crate::i18n::english() {
                    format!("This shortcut is already used by \"{}\".", other.label())
                } else {
                    format!("该快捷键已被「{}」占用。", other.label())
                });
                cx.notify();
                return;
            }
        }
        self.preferences.shortcuts.cancel();
        let mut settings = self.config_info.state.settings.clone();
        if chord == def.normalized_default(os) {
            settings.keybindings.remove(id);
        } else {
            settings.keybindings.insert(id.to_owned(), chord);
        }
        if settings.keybindings != self.config_info.state.settings.keybindings {
            self.save_preferences(settings, &["keybindings"], cx);
        } else {
            cx.notify();
        }
    }

    pub(crate) fn reset_shortcut(
        &mut self,
        id: &'static str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.preferences.shortcuts.cancel();
        let mut settings = self.config_info.state.settings.clone();
        if settings.keybindings.remove(id).is_some() {
            self.save_preferences(settings, &["keybindings"], cx);
        } else {
            cx.notify();
        }
    }

    pub(crate) fn reset_all_shortcuts(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.preferences.shortcuts.cancel();
        let mut settings = self.config_info.state.settings.clone();
        if !settings.keybindings.is_empty() {
            settings.keybindings.clear();
            self.save_preferences(settings, &["keybindings"], cx);
        } else {
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{MainTab, actions, ai_settings::AiProviders};
    use crate::persistence::DesktopRuntime;
    use crate::views::settings::SettingsTab;
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{Entity, TestAppContext, VisualTestContext, base::Root, size};
    use kun_core::ConfigStore;
    use kun_proto::Connection;

    fn init_store(cx: &mut TestAppContext, store: &ConfigStore) {
        cx.update(|cx| {
            cx.set_global(DesktopRuntime::with_config(store.clone()));
            cx.set_global(AiProviders::default());
            gpui_kit::init(cx);
        });
    }

    fn quick_actions_window(
        cx: &mut TestAppContext,
    ) -> (Entity<KunTerminalApp>, &mut VisualTestContext) {
        let mut holder = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let app = cx.new(|cx| {
                let mut app = KunTerminalApp::new(None, None, window, cx);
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
                app.current_tab = MainTab::Settings;
                app
            });
            cx.set_reduce_motion(true);
            holder = Some(app.clone());
            Root::new(app, window, cx)
        });
        let app = holder.unwrap();
        cx.simulate_resize(size(gpui_kit::px(1100.), gpui_kit::px(1400.)));
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.render_frame(cx);
            window.click("settings-tab-2", cx);
        });
        cx.run_until_parked();
        (app, cx)
    }

    #[gpui_kit::test]
    fn frequency_stepper_stays_compact_and_right_aligned(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("config.json"));
        init_store(cx, &store);
        let (_app, cx) = quick_actions_window(cx);
        for width in [1500., 760.] {
            cx.simulate_resize(size(px(width), px(840.)));
            cx.update(|window, cx| {
                window.render_frame(cx);
                let left = window.find("decrement").bounds().left();
                let right = window.find("increment").bounds().right();
                let edge = window.find("settings-record-history").bounds().right();
                // Measure inside the stepper's one-pixel border.
                let span = right - left;
                assert!((span - px(108.)).abs() <= px(1.), "stepper width: {span:?}");
                assert!(
                    (edge - right).abs() <= px(2.),
                    "switch: {edge:?}, stepper: {right:?}"
                );
            });
        }
    }

    #[gpui_kit::test]
    fn quick_actions_frequency_min_saves_and_tracks_other_windows(cx: &mut TestAppContext) {
        use crate::terminal_view::history::History;
        use gpui_kit::component::input::InputEvent;
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("config.json"));
        init_store(cx, &store);
        let (other, _) = quick_actions_window(cx);
        let (app, cx) = quick_actions_window(cx);
        let input = cx.update(|window, cx| {
            window.render_frame(cx);
            let input = app.read(cx).preferences.frequency_min.clone();
            assert_eq!(input.read(cx).value(), "5");
            window.click("increment", cx);
            input
        });
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(400));
        cx.update(|window, cx| {
            assert_eq!(cx.global::<History>().frequency_min, 6);
            assert_eq!(
                other.read(cx).preferences.frequency_min.read(cx).value(),
                "6"
            );
            input.update(cx, |i, cx| {
                i.replace_all("17", window, cx);
                cx.emit(InputEvent::Blur);
            });
        });
        cx.update(|window, cx| {
            assert_eq!(cx.global::<History>().frequency_min, 17);
            input.update(cx, |i, cx| {
                i.replace_all("", window, cx);
                cx.emit(InputEvent::Blur);
            });
        });
        cx.update(|_, cx| {
            assert_eq!(input.read(cx).value(), "17");
            cx.global_mut::<History>().set_frequency_min(3);
        });
        cx.update(|_, cx| assert_eq!(input.read(cx).value(), "3"));
    }

    #[gpui_kit::test]
    fn quick_actions_share_settings_and_keep_the_history_drawer_in_sync(cx: &mut TestAppContext) {
        use crate::terminal_view::history::History;
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("config.json"));
        init_store(cx, &store);
        let (other, _) = quick_actions_window(cx);
        let (app, cx) = quick_actions_window(cx);
        cx.update(|window, cx| {
            window.render_frame(cx);
            for id in ["settings-record-history", "settings-auto-apply-aliases"] {
                assert_eq!(window.find(id).checked(), Some(true));
                window.click(id, cx);
                window.render_frame(cx);
                assert_eq!(window.find(id).checked(), Some(false));
            }
            assert!(!cx.global::<History>().enabled);
            assert!(!crate::persistence::auto_apply_aliases(cx));
        });
        cx.run_until_parked();
        assert!(!store.load_readonly().state.settings.auto_apply_aliases);
        assert!(dir.path().join("command-history.enc").is_file());
        cx.update(|window, cx| {
            assert!(!other.read(cx).config_info.state.settings.auto_apply_aliases);
            app.update(cx, |app, cx| app.switch_tab(MainTab::Terminal, window, cx));
            window.render_frame(cx);
            window.click("toggle-history-btn", cx);
            window.render_frame(cx);
            window.click("history-enabled", cx);
            assert!(cx.global::<History>().enabled);
            app.update(cx, |app, cx| app.switch_tab(MainTab::Settings, window, cx));
            window.render_frame(cx);
            assert_eq!(window.find("settings-record-history").checked(), Some(true));
            assert_eq!(
                window.find("settings-auto-apply-aliases").checked(),
                Some(false)
            );
        });
    }

    #[gpui_kit::test]
    fn quick_actions_respect_saved_alias_opt_out_and_failed_writes(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let store = ConfigStore::at(path.clone());
        std::fs::write(&path, r#"{"settings":{"autoApplyAliases":false}}"#).unwrap();
        init_store(cx, &store);
        let (_, cx) = quick_actions_window(cx);
        cx.update(|window, cx| {
            window.render_frame(cx);
            let id = "settings-auto-apply-aliases";
            assert_eq!(window.find(id).checked(), Some(false));
            std::fs::write(&path, "invalid").unwrap();
            window.click(id, cx);
            window.render_frame(cx);
            assert_eq!(window.find(id).checked(), Some(false));
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "invalid");
            std::fs::write(&path, "{}").unwrap();
            window.click(id, cx);
            assert!(crate::persistence::auto_apply_aliases(cx));
            assert!(store.load_readonly().state.settings.auto_apply_aliases);
        });
    }

    fn show_lower_shortcuts(window: &mut Window, cx: &mut App) {
        window.scroll(
            "shortcut-recorder-findInTerminal",
            gpui_kit::ScrollDelta::Lines(gpui_kit::point(0., -200.)),
            cx,
        );
        window.render_frame(cx);
    }

    #[gpui_kit::test]
    fn selection_shortcut_reserves_interrupt_and_rebinds_without_colliding_with_copilot(
        cx: &mut TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("config.json"));
        init_store(cx, &store);
        let (app, cx) = quick_actions_window(cx);
        let shortcut = actions::shortcut_def("askWithSelection").unwrap();
        assert_eq!(
            shortcut.default_chord(),
            if cfg!(target_os = "macos") {
                "cmd-shift-l"
            } else {
                "ctrl-shift-l"
            }
        );
        cx.update(|window, cx| {
            window.render_frame(cx);
            show_lower_shortcuts(window, cx);
            window.click("shortcut-recorder-askWithSelection", cx);
        });
        for chord in [
            "ctrl-c",
            actions::shortcut_def("toggleAi").unwrap().default_chord(),
        ] {
            cx.run_until_parked();
            cx.update(|window, cx| {
                window.press(chord, cx);
                let state = &app.read(cx).preferences.shortcuts;
                assert!(state.error.is_some(), "expected rejection for {chord}");
                assert_eq!(state.recording, Some(shortcut.id));
            });
        }
        cx.update(|window, cx| window.press("ctrl-alt-9", cx));
        cx.run_until_parked();
        assert_eq!(
            store.load_readonly().state.settings.keybindings[shortcut.id],
            "ctrl-alt-9"
        );
        cx.update(|window, cx| {
            window.render_frame(cx);
            window.click("shortcut-reset-askWithSelection", cx);
        });
        cx.run_until_parked();
        assert!(
            !store
                .load_readonly()
                .state
                .settings
                .keybindings
                .contains_key(shortcut.id)
        );
    }

    #[gpui_kit::test]
    fn settings_rebinds_conflicts_and_resets_shortcuts(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("config.json"));
        init_store(cx, &store);
        let (app, cx) = quick_actions_window(cx);

        // Record a fresh chord for Increase Font Size.
        cx.update(|window, cx| {
            window.render_frame(cx);
            assert_eq!(app.read(cx).settings_tab, SettingsTab::QuickActions);
            assert!(
                window
                    .try_find("shortcut-recorder-increaseFontSize")
                    .is_some()
            );
            show_lower_shortcuts(window, cx);
            window.click("shortcut-recorder-increaseFontSize", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.render_frame(cx);
            assert_eq!(
                app.read(cx).preferences.shortcuts.recording,
                Some("increaseFontSize")
            );
            window.press("ctrl-alt-9", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.render_frame(cx);
            let state = app.read(cx);
            assert_eq!(state.preferences.shortcuts.recording, None);
            assert_eq!(
                state
                    .config_info
                    .state
                    .settings
                    .keybindings
                    .get("increaseFontSize")
                    .map(String::as_str),
                Some("ctrl-alt-9")
            );
            assert!(window.try_find("shortcut-reset-increaseFontSize").is_some());
        });
        assert_eq!(
            ConfigStore::at(dir.path().join("config.json"))
                .load_readonly()
                .state
                .settings
                .keybindings
                .get("increaseFontSize")
                .map(String::as_str),
            Some("ctrl-alt-9"),
            "shortcut overrides persist to config.json"
        );

        // The new chord works in the terminal; the default one no longer does.
        let before = cx.update(|_, cx| app.read(cx).terminal_workspace.read(cx).font_size());
        cx.update(|window, cx| {
            app.update(cx, |app, cx| app.switch_tab(MainTab::Terminal, window, cx));
            window.render_frame(cx);
            window.press("ctrl-alt-9", cx);
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert_eq!(
                app.read(cx).terminal_workspace.read(cx).font_size(),
                before + 1.0
            );
        });
        let after_custom = before + 1.0;
        cx.update(|window, cx| {
            window.render_frame(cx);
            let os = cx.platform_info().os;
            let default = actions::current_chord(
                actions::shortcut_def("increaseFontSize").unwrap(),
                &BTreeMap::new(),
                os,
            );
            window.press(&default, cx);
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert_eq!(
                app.read(cx).terminal_workspace.read(cx).font_size(),
                after_custom,
                "the old default chord must be unbound"
            );
        });

        // A chord already used by another shortcut is rejected with a message.
        cx.update(|window, cx| {
            app.update(cx, |app, cx| app.switch_tab(MainTab::Settings, window, cx));
            window.render_frame(cx);
            window.click("shortcut-recorder-findInTerminal", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.render_frame(cx);
            let os = cx.platform_info().os;
            let taken = actions::current_chord(
                actions::shortcut_def("newLocalTab").unwrap(),
                &BTreeMap::new(),
                os,
            );
            window.press(&taken, cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.render_frame(cx);
            let state = app.read(cx);
            let error = state
                .preferences
                .shortcuts
                .error
                .as_deref()
                .expect("conflict should be reported");
            assert!(error.contains("新建本地终端标签"), "{error}");
            assert_eq!(
                state.preferences.shortcuts.recording,
                Some("findInTerminal")
            );
            assert!(
                !state
                    .config_info
                    .state
                    .settings
                    .keybindings
                    .contains_key("findInTerminal")
            );
            window.press("escape", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.render_frame(cx);
            let state = app.read(cx);
            assert_eq!(state.preferences.shortcuts.recording, None);
            assert!(state.preferences.shortcuts.error.is_none());
            show_lower_shortcuts(window, cx);
            window.click("shortcut-reset-increaseFontSize", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.render_frame(cx);
            assert!(
                app.read(cx)
                    .config_info
                    .state
                    .settings
                    .keybindings
                    .is_empty()
            );
            assert!(window.try_find("shortcut-reset-increaseFontSize").is_none());
        });
        assert!(
            ConfigStore::at(dir.path().join("config.json"))
                .load_readonly()
                .state
                .settings
                .keybindings
                .is_empty()
        );

        // Restoring the default chord makes it work again and drops the custom one.
        cx.update(|window, cx| {
            app.update(cx, |app, cx| app.switch_tab(MainTab::Terminal, window, cx));
            window.render_frame(cx);
            let os = cx.platform_info().os;
            let default = actions::current_chord(
                actions::shortcut_def("increaseFontSize").unwrap(),
                &BTreeMap::new(),
                os,
            );
            window.press(&default, cx);
        });
        cx.run_until_parked();
        cx.update(|widget, cx| {
            assert_eq!(
                app.read(cx).terminal_workspace.read(cx).font_size(),
                after_custom + 1.0
            );
            widget.render_frame(cx);
            widget.press("ctrl-alt-9", cx);
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert_eq!(
                app.read(cx).terminal_workspace.read(cx).font_size(),
                after_custom + 1.0,
                "the previous custom chord must be unbound after reset"
            );
        });
    }

    #[test]
    fn chords_require_modifiers_and_format_per_platform() {
        assert!(actions::valid_chord("ctrl-shift-t", OperatingSystem::Windows).is_some());
        assert!(actions::valid_chord("f5", OperatingSystem::Windows).is_some());
        assert!(actions::valid_chord("a", OperatingSystem::Windows).is_none());
        assert!(actions::valid_chord("shift-a", OperatingSystem::Windows).is_none());
        assert_eq!(
            actions::format_shortcut("ctrl-shift-t", OperatingSystem::Windows),
            "Ctrl+Shift+T"
        );
        assert_eq!(
            actions::format_shortcut("cmd-shift-t", OperatingSystem::Mac),
            "⇧⌘T"
        );
    }
}
