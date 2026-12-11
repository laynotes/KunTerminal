use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{AppContext, Context, Entity, Window};
use kun_proto::Settings;

use super::KunTerminalApp;

pub(crate) struct PreferenceInputs {
    pub keepalive: Entity<InputState>,
    pub transfers: Entity<InputState>,
    pub font: Entity<InputState>,
    pub error: Option<String>,
    pub saved_group: Option<bool>,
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
        let font = input(settings.terminal_font_family.clone());
        for (field, general) in [(&keepalive, true), (&transfers, true), (&font, false)] {
            cx.subscribe_in(
                field,
                window,
                move |app, _, event, window, cx| match event {
                    InputEvent::PressEnter { .. } => {
                        app.save_preference_inputs(general, window, cx)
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
            font,
            error: None,
            saved_group: None,
        }
    }
}

impl KunTerminalApp {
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
                self.preferences.error = Some(crate::i18n::tr("请输入整数。").to_owned());
                cx.notify();
                return;
            };
            settings.keepalive = keepalive;
            settings.max_transfers = transfers;
            &["keepalive", "maxTransfers"]
        } else {
            settings.terminal_font_family =
                self.preferences.font.read(cx).value().trim().to_owned();
            &["terminalFontFamily"]
        };
        if self.save_preferences(settings, fields, cx) {
            let saved = &self.config_info.state.settings;
            let fields = if general {
                vec![
                    (&self.preferences.keepalive, saved.keepalive.to_string()),
                    (&self.preferences.transfers, saved.max_transfers.to_string()),
                ]
            } else {
                vec![(&self.preferences.font, saved.terminal_font_family.clone())]
            };
            for (field, value) in fields {
                field.update(cx, |input, cx| input.set_value(value, window, cx));
            }
            self.preferences.saved_group = Some(general);
            if general {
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

    fn save_preferences(
        &mut self,
        settings: Settings,
        fields: &[&str],
        cx: &mut Context<Self>,
    ) -> bool {
        match self.config_store.save_preferences(&settings, fields) {
            Ok(settings) => {
                crate::i18n::set_language(&settings.language);
                self.terminal_workspace.update(cx, |ws, cx| {
                    ws.set_font_family(&settings.terminal_font_family, cx);
                    ws.set_font_size(settings.terminal_font_size as f32, cx);
                });
                self.config_info.state.settings = settings;
                self.config_info.loaded_from_disk = true;
                self.preferences.error = None;
                cx.notify();
                true
            }
            Err(err) => {
                self.preferences.error = Some(err.to_string());
                self.push_log("danger", &err.to_string(), cx);
                false
            }
        }
    }
}
