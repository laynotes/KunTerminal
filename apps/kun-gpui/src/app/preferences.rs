mod fonts;

use gpui_kit::component::WindowExt;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{AppContext, Context, Entity, Task, Window};
use kun_core::daemon::{DaemonBackend, DaemonStatus};
use kun_proto::Settings;

use super::connections::ConnectedProfiles;
use super::{Appearance, KunTerminalApp};

pub(crate) struct PreferenceInputs {
    pub keepalive: Entity<InputState>,
    pub transfers: Entity<InputState>,
    pub font: Option<fonts::FontPicker>,
    font_scan: Option<Task<()>>,
    pub daemon_status: DaemonStatus,
    pub daemon_stopping: bool,
    pub daemon_error: Option<String>,
    daemon_probe: Option<Task<()>>,
    pub error: Option<String>,
    pub saved_group: Option<bool>,
    pub font_license: Option<usize>,
}

impl PreferenceInputs {
    pub(super) fn new(
        settings: &Settings,
        window: &mut Window,
        cx: &mut Context<KunTerminalApp>,
    ) -> Self {
        let mut input =
            |value: String| cx.new(|cx| InputState::new(window, cx).default_value(value));
        let keepalive = input(settings.keepalive.to_string());
        let transfers = input(settings.max_transfers.to_string());
        for field in [&keepalive, &transfers] {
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
            keepalive,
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
                self.preferences.error = Some("请输入整数。".to_owned());
                cx.notify();
                return;
            };
            settings.keepalive = keepalive;
            settings.max_transfers = transfers;
            &["keepalive", "maxTransfers"]
        } else {
            let Some(font) = &self.preferences.font else { return };
            settings.terminal_font_family = font.value(cx);
            &["terminalFontFamily"]
        };
        if self.save_preferences(settings, fields, cx) {
            self.preferences.saved_group = Some(general);
            if general {
                let saved = &self.config_info.state.settings;
                for (field, value) in [
                    (&self.preferences.keepalive, saved.keepalive.to_string()),
                    (&self.preferences.transfers, saved.max_transfers.to_string()),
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
                        app.preferences.daemon_error = Some(detail.clone());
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

    fn save_preferences(
        &mut self,
        settings: Settings,
        fields: &[&str],
        cx: &mut Context<Self>,
    ) -> bool {
        match self.config_store.save_preferences(&settings, fields) {
            Ok(settings) => {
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
                self.config_info.state.settings = settings;
                self.config_info.loaded_from_disk = true;
                self.preferences.error = None;
                cx.notify();
                true
            }
            Err(err) => {
                self.push_log("danger", err.to_string(), cx);
                self.preferences.error = Some(err.to_string());
                false
            }
        }
    }
}
