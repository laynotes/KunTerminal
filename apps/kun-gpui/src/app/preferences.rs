mod fonts;

use gpui_kit::component::WindowExt;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{AppContext, Context, Entity, Task, Window};
use kun_core::daemon::{DaemonBackend, DaemonStatus};
use kun_proto::Settings;

use super::connections::ConnectedProfiles;
use super::{Appearance, KunTerminalApp};
use crate::feedback::{FormError, Timed};

struct RetryPolicyChanged(kun_proto::ReconnectSettings);
impl gpui_kit::Global for RetryPolicyChanged {}

pub(crate) struct PreferenceInputs {
    pub diagnostics: super::diagnostics::Center,
    pub shortcuts: super::shortcuts::ShortcutsUi,
    pub keepalive: Entity<InputState>,
    pub attempts: Entity<InputState>,
    pub initial_delay: Entity<InputState>,
    pub max_delay: Entity<InputState>,
    pub transfers: Entity<InputState>,
    pub font: Option<fonts::FontPicker>,
    font_scan: Option<Task<()>>,
    pub daemon_status: DaemonStatus,
    pub daemon_stopping: bool,
    pub daemon_error: Option<Timed<String>>,
    daemon_probe: Option<Task<()>>,
    pub error: Option<FormError>,
    pub saved_group: Option<Timed<bool>>,
    pub font_license: Option<usize>,
}

impl PreferenceInputs {
    pub(super) fn new(
        settings: &Settings,
        window: &mut Window,
        cx: &mut Context<KunTerminalApp>,
    ) -> Self {
        cx.observe_global_in::<RetryPolicyChanged>(window, |app, window, cx| {
            let current = cx.global::<RetryPolicyChanged>().0;
            let previous = app.config_info.state.settings.ssh_reconnect;
            if previous != current {
                app.config_info.state.settings.ssh_reconnect = current;
                for (input, old, new) in [
                    (
                        &app.preferences.attempts,
                        previous.attempts,
                        current.attempts,
                    ),
                    (
                        &app.preferences.initial_delay,
                        previous.initial_seconds,
                        current.initial_seconds,
                    ),
                    (
                        &app.preferences.max_delay,
                        previous.max_seconds,
                        current.max_seconds,
                    ),
                ] {
                    if input.read(cx).value().trim().parse::<u32>() == Ok(old) && old != new {
                        input.update(cx, |field, cx| field.set_value(new.to_string(), window, cx));
                    }
                }
                cx.notify();
            }
            app.terminal_workspace
                .update(cx, |ws, cx| ws.recheck_retries(cx));
        })
        .detach();
        let mut input =
            |value: String| cx.new(|cx| InputState::new(window, cx).default_value(value));
        let keepalive = input(settings.keepalive.to_string());
        let transfers = input(settings.max_transfers.to_string());
        let attempts = input(settings.ssh_reconnect.attempts.to_string());
        let initial_delay = input(settings.ssh_reconnect.initial_seconds.to_string());
        let max_delay = input(settings.ssh_reconnect.max_seconds.to_string());
        for field in [
            &keepalive,
            &transfers,
            &attempts,
            &initial_delay,
            &max_delay,
        ] {
            cx.subscribe_in(
                field,
                window,
                move |app, _, event, window, cx| match event {
                    InputEvent::PressEnter { .. } => {
                        app.save_preference_inputs(true, window, cx)
                    }
                    InputEvent::Change => cx.notify(),
                    _ => {}
                },
            )
            .detach();
        }
        Self {
            diagnostics: Default::default(),
            shortcuts: super::shortcuts::ShortcutsUi::new(cx),
            keepalive,
            attempts,
            initial_delay,
            max_delay,
            transfers,
            font: None,
            font_scan: None,
            daemon_status: DaemonStatus::default(),
            daemon_stopping: false,
            daemon_error: None,
            daemon_probe: None,
            error: None,
            saved_group: None,
            font_license: None,
        }
    }
}

impl KunTerminalApp {
    pub(crate) fn set_auto_reconnect(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let mut settings = self.config_info.state.settings.clone();
        settings.ssh_reconnect.enabled = enabled;
        self.save_preferences(settings, &["sshReconnect"], cx);
    }

    pub(crate) fn show_font_license(&mut self, index: Option<usize>, cx: &mut Context<Self>) {
        self.preferences.font_license = index;
        cx.notify();
    }

    pub(crate) fn save_preference_inputs(
        &mut self,
        general: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut settings = self.config_info.state.settings.clone();
        let fields: &[&str] = if general {
            let keepalive = self
                .preferences
                .keepalive
                .read(cx)
                .value()
                .trim()
                .parse::<i32>();
            let transfers = self
                .preferences
                .transfers
                .read(cx)
                .value()
                .trim()
                .parse::<i32>();
            let (Ok(keepalive), Ok(transfers)) = (keepalive, transfers) else {
                self.preferences.error = Some(FormError::Validation("请输入整数。".to_owned()));
                cx.notify();
                return;
            };
            settings.keepalive = keepalive;
            settings.max_transfers = transfers;
            let number = |field: &Entity<InputState>| field.read(cx).value().trim().parse::<u32>();
            let (Ok(attempts @ 1..=20), Ok(initial_seconds @ 1..=300), Ok(max_seconds @ 1..=300)) = (
                number(&self.preferences.attempts),
                number(&self.preferences.initial_delay),
                number(&self.preferences.max_delay),
            ) else {
                self.preferences.error = Some(FormError::Validation("重试次数须为 1–20，间隔须为 1–300 秒。".into()));
                cx.notify();
                return;
            };
            if max_seconds < initial_seconds {
                self.preferences.error = Some(FormError::Validation("最大间隔不能小于初始间隔。".into()));
                cx.notify();
                return;
            }
            settings.ssh_reconnect.attempts = attempts;
            settings.ssh_reconnect.initial_seconds = initial_seconds;
            settings.ssh_reconnect.max_seconds = max_seconds;
            &["keepalive", "maxTransfers", "sshReconnect"]
        } else {
            let Some(font) = &self.preferences.font else { return };
            settings.terminal_font_family = font.value(cx);
            &["terminalFontFamily"]
        };
        if self.save_preferences(settings, fields, cx) {
            self.preferences.saved_group = Some(Timed::new(general, cx, |app| {
                app.preferences.saved_group = None;
            }));
            if general {
                let saved = &self.config_info.state.settings;
                for (field, value) in [
                    (&self.preferences.keepalive, saved.keepalive.to_string()),
                    (&self.preferences.transfers, saved.max_transfers.to_string()),
                    (
                        &self.preferences.attempts,
                        saved.ssh_reconnect.attempts.to_string(),
                    ),
                    (
                        &self.preferences.initial_delay,
                        saved.ssh_reconnect.initial_seconds.to_string(),
                    ),
                    (
                        &self.preferences.max_delay,
                        saved.ssh_reconnect.max_seconds.to_string(),
                    ),
                ] {
                    field.update(cx, |input, cx| input.set_value(value, window, cx));
                }
                self.start_sftp_transfers(window, cx);
            }
        }
    }

    pub(crate) fn set_terminal_font_size(&mut self, size: f32, cx: &mut Context<Self>) {
        let mut settings = self.config_info.state.settings.clone();
        settings.terminal_font_size = (size.round() as i32).clamp(10, 32);
        if settings.terminal_font_size != self.config_info.state.settings.terminal_font_size {
            self.save_preferences(settings, &["terminalFontSize"], cx);
        }
    }

    pub(crate) fn set_language(&mut self, language: &str, cx: &mut Context<Self>) {
        let mut settings = self.config_info.state.settings.clone();
        settings.language = language.into();
        self.save_preferences(settings, &["language"], cx);
    }

    pub(crate) fn set_animations(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let mut settings = self.config_info.state.settings.clone();
        settings.enable_animate = enabled;
        self.save_preferences(settings, &["enableAnimate"], cx);
    }

    pub(crate) fn refresh_daemon_status(&mut self, cx: &mut Context<Self>) {
        let dir = self.config_store.config_dir().join("run");
        let work = cx.background_executor().spawn(async move { DaemonBackend::status(&dir) });
        self.preferences.daemon_probe = Some(cx.spawn(async move |this, cx| {
            let status = work.await;
            let _ = this.update(cx, |app, cx| {
                app.preferences.daemon_status = status;
                cx.notify();
            });
        }));
    }

    pub(crate) fn set_background_session_service(
        &mut self,
        enabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut settings = self.config_info.state.settings.clone();
        if settings.background_session_service == enabled {
            return;
        }
        settings.background_session_service = enabled;
        if self.save_preferences(settings, &["backgroundSessionService"], cx) {
            self.preferences.daemon_error = None;
            let message = if enabled != self.backend.is_daemon() {
                crate::i18n::tr("已保存，重启应用后生效。")
            } else {
                crate::i18n::tr("已保存")
            };
            window.push_notification(
                crate::views::controls::notice_notification(message, cx),
                cx,
            );
            self.refresh_daemon_status(cx);
        }
    }

    pub(crate) fn stop_background_session_service(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.preferences.daemon_stopping {
            return;
        }
        self.preferences.daemon_stopping = true;
        self.preferences.daemon_error = None;
        cx.notify();
        let dir = self.config_store.config_dir().join("run");
        let work = cx.background_executor().spawn(async move { DaemonBackend::shutdown(&dir) });
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |app, window, cx| {
                app.preferences.daemon_stopping = false;
                match result {
                    Ok(true) => {
                        app.preferences.daemon_status = DaemonStatus::default();
                        app.preferences.daemon_error = None;
                        ConnectedProfiles::refresh(cx);
                        window.push_notification(
                            crate::views::controls::notice_notification(
                                crate::i18n::tr("已停止后台会话服务"),
                                cx,
                            ),
                            cx,
                        );
                        app.push_log("info", "已停止后台会话服务", cx);
                    }
                    Ok(false) => {
                        app.preferences.daemon_status = DaemonStatus::default();
                        app.preferences.daemon_error = None;
                        window.push_notification(
                            crate::views::controls::notice_notification(
                                crate::i18n::tr("当前没有运行中的后台会话服务"),
                                cx,
                            ),
                            cx,
                        );
                    }
                    Err(err) => {
                        let detail = err.to_string();
                        app.preferences.daemon_error = Some(Timed::new(detail.clone(), cx, |app| {
                            app.preferences.daemon_error = None;
                        }));
                        let message =
                            crate::i18n::Message::Failure("停止后台服务失败。", detail);
                        window.push_notification(
                            crate::views::controls::error_notification(message.text(), cx),
                            cx,
                        );
                        app.push_log("warning", message, cx);
                        app.refresh_daemon_status(cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn save_preferences(
        &mut self,
        settings: Settings,
        fields: &[&str],
        cx: &mut Context<Self>,
    ) -> bool {
        match self.config_store.save_preferences(&settings, fields) {
            Ok(settings) => {
                if fields.contains(&"sshReconnect") {
                    cx.set_global(RetryPolicyChanged(settings.ssh_reconnect));
                }
                crate::i18n::set_language(&settings.language, cx);
                if cx.global::<Appearance>().animate != settings.enable_animate {
                    cx.global_mut::<Appearance>().animate = settings.enable_animate;
                    Appearance::apply_motion(settings.enable_animate, cx);
                    cx.refresh_windows();
                }
                self.terminal_workspace.update(cx, |ws, cx| {
                    ws.set_font_family(&settings.terminal_font_family, cx);
                    ws.set_font_size(settings.terminal_font_size as f32, cx);
                });
                if let Some(terminal) = &self.ide.terminal {
                    terminal.update(cx, |view, cx| {
                        view.set_font_family(&settings.terminal_font_family, cx);
                        view.set_font_size(settings.terminal_font_size as f32, cx);
                    });
                }
                let keybindings = fields
                    .contains(&"keybindings")
                    .then(|| settings.keybindings.clone());
                self.config_info.state.settings = settings;
                if let Some(keybindings) = keybindings {
                    super::actions::apply_shortcut_overrides(cx, &keybindings);
                }
                self.config_info.loaded_from_disk = true;
                self.preferences.error = None;
                cx.notify();
                true
            }
            Err(err) => {
                self.push_log("danger", err.to_string(), cx);
                self.preferences.error = Some(FormError::Operation(Timed::new(err.to_string(), cx, |app| {
                    app.preferences.error = None;
                })));
                false
            }
        }
    }
}

#[cfg(test)]
mod reconnect_tests {
    use super::*;
    use crate::app::{MainTab, ai_settings::AiProviders, connections::ConnectionAction};
    use crate::persistence::DesktopRuntime;
    use gpui_kit::{TestAppContext, base::Root, px, size, test::TestWindowExt};
    use kun_core::ConfigStore;
    use kun_proto::Connection;

    #[gpui_kit::test]
    fn validates_and_saves_backoff_and_per_host_override(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("config.json"));
        let profile = store
            .save_connection(Connection {
                id: "demo".into(),
                host: "test.invalid".into(),
                username: "demo".into(),
                name: "Demo".into(),
                ..Default::default()
            })
            .unwrap();
        cx.update(|app| {
            app.set_global(DesktopRuntime::with_config(store.clone()));
            app.set_global(AiProviders::default());
            gpui_kit::init(app);
        });
        let mut holder = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let app = cx.new(|cx| {
                let mut app = KunTerminalApp::new(None, None, window, cx);
                app.current_tab = MainTab::Settings;
                app
            });
            holder = Some(app.clone());
            cx.set_reduce_motion(true);
            Root::new(app, window, cx)
        });
        let app = holder.unwrap();
        cx.simulate_resize(size(px(1260.), px(950.)));
        cx.update(|window, cx| {
            window.render_frame(cx);
            app.update(cx, |app, cx| {
                app.set_auto_reconnect(true, cx);
                app.preferences
                    .attempts
                    .update(cx, |input, cx| input.set_value("0", window, cx));
                app.save_preference_inputs(true, window, cx);
                assert!(app.preferences.error.is_some());
                assert_eq!(
                    store.load_readonly().state.settings.ssh_reconnect.attempts,
                    5
                );
                app.preferences
                    .attempts
                    .update(cx, |input, cx| input.set_value("3", window, cx));
                app.save_preference_inputs(true, window, cx);
                assert!(app.preferences.error.is_none());
                app.current_tab = MainTab::Connections;
            });
        });
        let settings = store.load_readonly().state.settings;
        assert!(settings.ssh_reconnect.enabled);
        assert_eq!(settings.ssh_reconnect.attempts,3);
        for (button,value) in [("retry-off",Some(false)),("retry-on",Some(true)),("retry-inherit",None)] {
            cx.update(|window,cx| {
                app.update(cx,|app,cx|app.handle_connection_action(ConnectionAction::Edit(profile.id.clone()),window,cx));
                window.render_frame(cx);
                window.click(button, cx);
                window.click("connection-save", cx);
            });
            assert_eq!(
                store.load_readonly().state.connections[0].auto_reconnect,
                value
            );
        }
    }
}
