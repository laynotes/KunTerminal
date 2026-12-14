use gpui_kit::component::WindowExt;
use gpui_kit::component::notification::NotificationType;
use gpui_kit::{App, AppContext, AsyncApp, Context, Global, Window};
use kun_core::ConfigLoadResult;
use kun_core::ai::{
    LOCAL_CLI_PRESETS, LocalCliOption, local_cli_supports_images, preferred_local_cli,
    start_cli_discovery,
};
use kun_proto::AIProviderSettings;

use super::{AiFeedback, KunTerminalApp};
use crate::i18n::tr;

/// All windows share the same discovery result and saved, redacted provider.
/// Unsubmitted form fields stay local to their window.
#[derive(Default)]
pub(crate) struct AiProviders {
    pub current: AIProviderSettings,
    pub local: Vec<LocalCliOption>,
    pub scanning: bool,
    pub scan_error: Option<String>,
    pub saving: bool,
    pub skills: Vec<(String, String)>,
}

impl Global for AiProviders {}

pub(crate) enum ProviderChoice {
    Local(String),
    OpenAi(String),
}

impl AiProviders {
    pub(crate) fn init(config: &ConfigLoadResult, cx: &mut App) {
        if cx.has_global::<Self>() {
            return;
        }
        cx.set_global(Self {
            current: config.state.settings.ai.clone(),
            skills: skill_names(config),
            ..Self::default()
        });
        Self::refresh(cx);
    }

    pub(crate) fn refresh(cx: &mut App) {
        if cx.global::<Self>().scanning {
            return;
        }
        let job = match start_cli_discovery() {
            Ok(job) => job,
            Err(err) => {
                cx.global_mut::<Self>().scan_error = Some(err.to_string());
                return;
            }
        };
        let providers = cx.global_mut::<Self>();
        providers.scanning = true;
        providers.scan_error = None;
        cx.spawn(async move |cx| {
            let result = job.await;
            cx.update_global::<Self, _>(|providers, _| {
                providers.scanning = false;
                match result {
                    Ok(options) => providers.local = options,
                    Err(err) => providers.scan_error = Some(err.to_string()),
                }
            });
        })
        .detach();
    }

    pub(crate) fn using_openai(&self) -> bool {
        self.current.mode.trim().eq_ignore_ascii_case("openai")
    }

    pub(crate) fn selected_local(&self) -> Option<&LocalCliOption> {
        preferred_local_cli(&self.current.local_command, &self.local)
    }

    pub(crate) fn custom_command(&self) -> Option<&str> {
        let command = self.current.local_command.trim();
        if command.is_empty() || is_preset(command) {
            return None;
        }
        Some(command)
    }

    pub(crate) fn label(&self) -> String {
        if self.using_openai() {
            return match self.current.openai_model.trim() {
                "" => "OpenAI".into(),
                name => name.into(),
            };
        }
        if let Some(option) = self.selected_local() {
            return option.label.into();
        }
        if self.custom_command().is_some() {
            return tr("自定义命令").into();
        }
        if self.scanning {
            return tr("检测中").into();
        }
        if self.scan_error.is_some() {
            return tr("检测失败").into();
        }
        tr("未检测到本地 CLI").into()
    }

    pub(crate) fn supports_images(&self) -> bool {
        if self.using_openai() {
            return self.current.openai_multi_modal;
        }
        self.selected_local().is_some()
            || self.custom_command().is_some_and(local_cli_supports_images)
    }

    pub(crate) fn local_unavailable(&self) -> bool {
        !self.using_openai() && self.custom_command().is_none() && self.selected_local().is_none()
    }

    pub(crate) fn models(&self) -> Vec<String> {
        let mut models = Vec::new();
        for name in std::iter::once(&self.current.openai_model).chain(&self.current.openai_models) {
            for model in name.split([',', '\n']).map(str::trim) {
                if !model.is_empty() && !models.iter().any(|existing| existing == model) {
                    models.push(model.to_owned());
                }
            }
        }
        models
    }
}

pub(super) fn is_preset(command: &str) -> bool {
    LOCAL_CLI_PRESETS.iter().any(|(_, name)| command == *name)
}

pub(super) fn skill_names(config: &ConfigLoadResult) -> Vec<(String, String)> {
    config
        .state
        .custom_ai_skills
        .iter()
        .filter_map(|item| Some((item["id"].as_str()?.into(), item["name"].as_str()?.into())))
        .collect()
}

impl KunTerminalApp {
    pub(crate) fn select_provider(
        &mut self,
        choice: ProviderChoice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let providers = cx.global::<AiProviders>();
        if providers.saving {
            return;
        }
        let mut next = providers.current.clone();
        next.openai_models = providers.models();
        let form = &mut self.ai_settings;
        match choice {
            ProviderChoice::Local(command) => {
                form.mode_openai = false;
                form.command
                    .update(cx, |input, cx| input.set_value(command.clone(), window, cx));
                next.mode = "local".into();
                next.local_command = command;
            }
            ProviderChoice::OpenAi(model) => {
                form.mode_openai = true;
                form.model
                    .update(cx, |input, cx| input.set_value(model.clone(), window, cx));
                next.mode = "openai".into();
                next.openai_model = model;
            }
        }
        self.persist_provider(next, false, window, cx);
    }

    pub(super) fn persist_provider(
        &mut self,
        next: AIProviderSettings,
        full_form: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if cx.global::<AiProviders>().saving {
            return;
        }
        cx.global_mut::<AiProviders>().saving = true;
        self.ai_settings.message = None;
        let store = self.config_store.clone();
        let save = cx.background_spawn(async move { store.save_ai_provider(next) });
        cx.spawn_in(window, async move |app, cx| {
            let result = save.await;
            // Finish the shared save even if the initiating window has closed.
            AsyncApp::update_global::<AiProviders, _>(cx, |providers, _| {
                providers.saving = false;
                if let Ok(saved) = &result {
                    providers.current = saved.clone();
                }
            });
            let _ = app.update_in(cx, |app, window, cx| {
                let form = &mut app.ai_settings;
                match result {
                    Ok(_) => {
                        if full_form {
                            form.key.update(cx, |key, cx| key.set_value("", window, cx));
                        }
                        if form.show_provider {
                            form.message = Some(AiFeedback::Success("模型服务已保存"));
                        }
                        app.config_info.loaded_from_disk = true;
                    }
                    Err(err) => {
                        form.message = Some(AiFeedback::Error(err.to_string()));
                        window.push_notification(
                            (NotificationType::Error, crate::i18n::error(&err)),
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(in crate::app) fn sync_ai_provider(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let saved = cx.global::<AiProviders>().current.clone();
        let old = &self.config_info.state.settings.ai;
        if *old != saved {
            let form = &mut self.ai_settings;
            for (input, previous, value) in [
                (&form.command, &old.local_command, &saved.local_command),
                (&form.model, &old.openai_model, &saved.openai_model),
                (&form.base_url, &old.openai_base_url, &saved.openai_base_url),
            ] {
                if previous != value && input.read(cx).value().trim() == previous.trim() {
                    input.update(cx, |input, cx| input.set_value(value.clone(), window, cx));
                }
            }
            if old.mode != saved.mode {
                form.mode_openai = saved.mode.trim().eq_ignore_ascii_case("openai");
            }
            if old.openai_multi_modal != saved.openai_multi_modal {
                form.images = saved.openai_multi_modal;
            }
            self.config_info.state.settings.ai = saved;
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sidebar_follows_discovery_without_overwriting_the_saved_command() {
        let mut providers = AiProviders::default();
        providers.current.local_command = "codex".into();
        assert!(providers.local_unavailable());
        providers.local = vec![
            LocalCliOption {
                label: "Codex",
                command: "codex",
                path: None,
            },
            LocalCliOption {
                label: "Claude",
                command: "claude",
                path: Some("bin/claude".into()),
            },
        ];
        assert_eq!(providers.label(), "Claude");
        assert!(!providers.local_unavailable());
        assert!(providers.supports_images());
        assert_eq!(providers.current.local_command, "codex");
        providers.local[0].path = Some("bin/codex".into());
        assert_eq!(providers.label(), "Codex");
        providers.current.local_command = "my-tool --model personal".into();
        assert_eq!(providers.custom_command(), Some("my-tool --model personal"));
        assert!(providers.selected_local().is_none());
        assert!(!providers.local_unavailable());
        assert!(!providers.supports_images());
    }

    #[test]
    fn menu_keeps_the_current_model_and_merges_legacy_lists() {
        let mut providers = AiProviders::default();
        providers.current.mode = " OpenAI ".into();
        providers.current.openai_model = "selected".into();
        providers.current.openai_models = vec!["other, selected".into(), " \nthird\nother".into()];
        assert_eq!(providers.label(), "selected");
        assert_eq!(providers.models(), ["selected", "other", "third"]);
    }
}
