use gpui_kit::component::WindowExt;
use gpui_kit::{App, AppContext, AsyncApp, BorrowAppContext, Context, Global, Window};
use kun_core::ConfigLoadResult;
use kun_core::ai::{
    LOCAL_CLI_PRESETS, LocalCliOption, local_cli_supports_images, normalize_reasoning_effort,
    preferred_local_cli, start_cli_model_enrichment, start_fast_cli_discovery,
    start_provider_models,
};
use kun_proto::{AIProviderSettings, AiApiProvider};

use super::{AiFeedback, KunTerminalApp};
use crate::brand::Brand;
use crate::feedback::FEEDBACK_DURATION;
use crate::i18n::tr;

pub(crate) const DEFAULT_PROVIDER_ID: &str = "default-openai";

/// All windows share the same discovery result and saved, redacted provider.
/// Unsubmitted form fields stay local to their window.
#[derive(Default)]
pub(crate) struct AiProviders {
    pub current: AIProviderSettings,
    pub(super) context: Option<kun_proto::AiContextSettings>,
    // Redacted values compare equal even after replacing a key or a header.
    pub(super) edits: std::collections::HashMap<String, u64>,
    pub local: Vec<LocalCliOption>,
    pub scanning: bool,
    pub(super) scan_failed: bool,
    pub(super) scan_error: Option<String>,
    pub(super) scan_timeout: Option<gpui_kit::Task<()>>,
    pub saving: bool,
    pub fetching_models: bool,
    pub fetch_error: Option<String>,
    pub(super) fetch_timeout: Option<gpui_kit::Task<()>>,
    pub skills: Vec<(String, String)>,
    /// Subprocess model discovery (`agy models` / `ollama list`) is opt-in:
    /// startup only scans paths and config files.
    pub(super) enrichment_requested: bool,
    pub(super) local_models_loaded: bool,
}

impl Global for AiProviders {}

pub(crate) enum ProviderChoice {
    Local {
        command: String,
        model: Option<String>,
    },
    Api {
        provider_id: String,
        model: String,
    },
}

impl ProviderChoice {
    pub(crate) fn local(command: impl Into<String>) -> Self {
        Self::Local {
            command: command.into(),
            model: None,
        }
    }

    pub(crate) fn local_model(command: impl Into<String>, model: impl Into<String>) -> Self {
        Self::Local {
            command: command.into(),
            model: Some(model.into()),
        }
    }

    pub(crate) fn api(provider_id: impl Into<String>, model: impl Into<String>) -> Self {
        Self::Api {
            provider_id: provider_id.into(),
            model: model.into(),
        }
    }
}

fn push_model(models: &mut Vec<String>, raw: &str) {
    for model in raw.split([',', '\n']).map(str::trim) {
        if !model.is_empty() && !models.iter().any(|existing| existing == model) {
            models.push(model.to_owned());
        }
    }
}

fn endpoint_host(url: &str) -> Option<String> {
    let trimmed = url.trim();
    let without_scheme = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
        .unwrap_or(trimmed);
    let authority = without_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default()
        .trim();
    let host = if authority.starts_with('[') {
        authority
    } else {
        authority
            .rsplit_once(':')
            .map(|(h, _)| h)
            .unwrap_or(authority)
    }
    .trim();
    (!host.is_empty()).then(|| host.to_owned())
}

pub(crate) fn strip_legacy_agy_effort_suffix(id: &str) -> &str {
    let lower = id.to_ascii_lowercase();
    for suffix in ["-xhigh", "-medium", "-high", "-low", "-max"] {
        if lower.ends_with(suffix) && id.len() > suffix.len() {
            return &id[..id.len() - suffix.len()];
        }
    }
    id
}

pub(crate) fn local_model_display_name<'a>(
    option: &'a LocalCliOption,
    model_id: &'a str,
) -> &'a str {
    let id = model_id.trim();
    if id.is_empty() {
        return "";
    }
    if let Some(model) = option.models.iter().find(|model| model.id == id) {
        let label = model.label.trim();
        if !label.is_empty() {
            return label;
        }
    }
    if option.command == "agy" {
        let base = strip_legacy_agy_effort_suffix(id);
        if base != id
            && let Some(model) = option.models.iter().find(|model| model.id == base)
        {
            let label = model.label.trim();
            if !label.is_empty() {
                return label;
            }
        }
    }
    id
}

impl AiProviders {
    pub(super) fn revision(&self, id: &str) -> u64 {
        self.edits.get(id).copied().unwrap_or_default()
    }

    // Discovery and API refresh are shared by all windows. Their detailed
    // messages expire independently, without changing discovery status.
    fn timeout(cx: &mut App, clear: fn(&mut Self)) -> gpui_kit::Task<()> {
        let timer = cx.background_executor().timer(FEEDBACK_DURATION);
        cx.spawn(async move |cx| {
            timer.await;
            cx.update_global::<Self, _>(|providers, _| clear(providers));
        })
    }

    fn scan_failure(&mut self, error: String, cx: &mut App) {
        self.scanning = false;
        self.scan_failed = true;
        self.scan_error = Some(error);
        self.scan_timeout = Some(Self::timeout(cx, |catalog| {
            catalog.scan_error = None;
            catalog.scan_timeout = None;
        }));
    }

    fn fetch_failure(&mut self, error: String, cx: &mut App) {
        self.fetch_error = Some(error);
        self.fetch_timeout = Some(Self::timeout(cx, Self::clear_fetch_error));
    }

    fn clear_fetch_error(&mut self) {
        self.fetch_timeout = None;
        self.fetch_error = None;
    }

    pub(crate) fn init(config: &ConfigLoadResult, cx: &mut App) {
        if cx.has_global::<Self>() {
            if cx.global::<Self>().context.is_none() {
                cx.global_mut::<Self>().context = Some(config.state.settings.ai_context.clone());
            }
            return;
        }
        cx.set_global(Self {
            current: config.state.settings.ai.clone(),
            context: Some(config.state.settings.ai_context.clone()),
            skills: skill_names(config),
            ..Self::default()
        });
        // Opening the app only scans installed CLI paths and config files;
        // model discovery that launches external CLIs stays lazy so merely
        // opening the app never starts agy or ollama.
        Self::start_scan(cx);
    }

    /// Lazily run subprocess model discovery the first time a surface needs
    /// the full model list (model picker, AI settings).
    pub(crate) fn ensure_local_models(cx: &mut App) {
        let should_start = {
            let providers = cx.global_mut::<Self>();
            if providers.local_models_loaded {
                return;
            }
            providers.enrichment_requested = true;
            !providers.scanning
        };
        if should_start {
            Self::start_scan(cx);
        }
    }

    /// Explicit refresh button: rescan paths and subprocess models.
    pub(crate) fn refresh(cx: &mut App) {
        let should_start = {
            let providers = cx.global_mut::<Self>();
            providers.enrichment_requested = true;
            providers.local_models_loaded = false;
            !providers.scanning
        };
        if should_start {
            Self::start_scan(cx);
        }
    }

    fn start_scan(cx: &mut App) {
        if cx.global::<Self>().scanning {
            return;
        }
        let job = match start_fast_cli_discovery() {
            Ok(job) => job,
            Err(err) => {
                cx.update_global::<Self, _>(|providers, cx| {
                    providers.scan_failure(err.to_string(), cx);
                    providers.clear_fetch_error();
                });
                return;
            }
        };
        let providers = cx.global_mut::<Self>();
        providers.scanning = true;
        providers.scan_failed = false;
        providers.scan_error = None;
        providers.scan_timeout = None;
        providers.clear_fetch_error();
        cx.spawn(async move |cx| {
            let fast_options = match job.await {
                Ok(options) => options,
                Err(err) => {
                    cx.update_global::<Self, _>(|providers, cx| {
                        providers.scan_failure(err.to_string(), cx);
                    });
                    return;
                }
            };
            let needs_enrichment = fast_options.iter().any(|option| {
                option.path.is_some()
                    && (option.command == "agy" || option.command.starts_with("ollama"))
            });
            let should_enrich = {
                let mut should = false;
                cx.update_global::<Self, _>(|providers, _| {
                    let mut merged = fast_options.clone();
                    for option in &mut merged {
                        if (option.command == "agy" || option.command.starts_with("ollama"))
                            && option.models.is_empty()
                            && let Some(prev) = providers
                                .local
                                .iter()
                                .find(|prev| prev.command == option.command)
                            && !prev.models.is_empty()
                        {
                            option.models = prev.models.clone();
                        }
                    }
                    providers.local = merged;
                    if !needs_enrichment {
                        providers.scanning = false;
                        providers.local_models_loaded = true;
                        providers.enrichment_requested = false;
                    } else if providers.enrichment_requested {
                        providers.enrichment_requested = false;
                        should = true;
                    } else {
                        providers.scanning = false;
                    }
                });
                should
            };
            if !should_enrich {
                return;
            }
            cx.update_global::<Self, _>(|providers, _| {
                providers.scanning = true;
            });
            let enrich_job = match start_cli_model_enrichment(fast_options) {
                Ok(job) => job,
                Err(err) => {
                    cx.update_global::<Self, _>(|providers, cx| {
                        providers.local_models_loaded = true;
                        providers.enrichment_requested = false;
                        providers.scan_failure(err.to_string(), cx);
                    });
                    return;
                }
            };
            let enriched = enrich_job.await;
            cx.update_global::<Self, _>(|providers, cx| {
                providers.local_models_loaded = true;
                providers.enrichment_requested = false;
                match enriched {
                    Ok(options) => {
                        providers.local = options;
                        providers.scanning = false;
                    }
                    Err(err) => providers.scan_failure(err.to_string(), cx),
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

    fn legacy_provider(&self) -> AiApiProvider {
        let mut models = Vec::new();
        push_model(&mut models, &self.current.openai_model);
        for name in &self.current.openai_models {
            push_model(&mut models, name);
        }
        let brand = Brand::from_base_url(&self.current.openai_base_url)
            .or_else(|| models.iter().find_map(|model| Brand::from_model(model)))
            .unwrap_or_else(|| {
                if self.current.openai_base_url.trim().is_empty() {
                    Brand::OpenAi
                } else {
                    Brand::Custom
                }
            });
        let name = if brand != Brand::Custom {
            brand.label().to_owned()
        } else {
            endpoint_host(&self.current.openai_base_url).unwrap_or_else(|| "OpenAI".to_owned())
        };
        AiApiProvider {
            id: DEFAULT_PROVIDER_ID.into(),
            name,
            kind: brand.kind().into(),
            base_url: self.current.openai_base_url.clone(),
            api_key: String::new(),
            models,
            multi_modal: self.current.openai_multi_modal,
            has_api_key: self.current.has_openai_api_key,
            ..Default::default()
        }
    }

    pub(crate) fn has_configured_api(&self) -> bool {
        !self.current.providers.is_empty()
            || self.current.has_openai_api_key
            || !self.current.openai_base_url.trim().is_empty()
            || !self.current.openai_model.trim().is_empty()
            || !self.current.openai_models.is_empty()
    }

    /// API providers shown in settings and the model picker. An untouched
    /// legacy configuration is presented as one editable `default-openai`
    /// provider so users can migrate without re-entering their key.
    pub(crate) fn api_providers(&self) -> Vec<AiApiProvider> {
        if self.current.providers.is_empty() {
            vec![self.legacy_provider()]
        } else {
            self.current.providers.clone()
        }
    }

    pub(crate) fn provider_by_id(&self, id: &str) -> Option<AiApiProvider> {
        if self.current.providers.is_empty() {
            return (id == DEFAULT_PROVIDER_ID).then(|| self.legacy_provider());
        }
        self.current
            .providers
            .iter()
            .find(|entry| entry.id == id)
            .cloned()
    }

    pub(crate) fn active_api_id(&self) -> Option<String> {
        let active = self.current.active_provider_id.trim();
        if !active.is_empty() {
            if self
                .current
                .providers
                .iter()
                .any(|entry| entry.id == active)
            {
                return Some(active.to_owned());
            }
        }
        if self.current.providers.is_empty() {
            return Some(DEFAULT_PROVIDER_ID.to_owned());
        }
        None
    }

    pub(crate) fn active_api(&self) -> Option<AiApiProvider> {
        let id = self.active_api_id()?;
        self.provider_by_id(&id)
    }

    /// Models known for one API provider, keeping the current selection at the
    /// top even if a remote refresh no longer returns it.
    pub(crate) fn provider_models(&self, provider: &AiApiProvider) -> Vec<String> {
        let mut models = Vec::new();
        if self.active_api_id().as_deref() == Some(provider.id.as_str()) {
            push_model(&mut models, &self.current.openai_model);
        }
        for entry in &provider.models {
            push_model(&mut models, entry);
        }
        models
    }

    #[allow(dead_code)]
    pub(crate) fn models(&self) -> Vec<String> {
        if let Some(provider) = self.active_api() {
            return self.provider_models(&provider);
        }
        let mut models = Vec::new();
        push_model(&mut models, &self.current.openai_model);
        for entry in &self.current.openai_models {
            push_model(&mut models, entry);
        }
        models
    }

    /// The context budget and its editor must share the actual model ID.
    /// A CLI display label may differ from the model it runs.
    pub(crate) fn context_model_name(&self) -> String {
        if self.using_openai() {
            return self.current.openai_model.trim().to_owned();
        }
        self.local_context_model_name()
    }

    pub(super) fn local_context_model_name(&self) -> String {
        let option = self.selected_local();
        let command = option.map_or(self.current.local_command.trim(), |cli| cli.command);
        let model = self.current.local_model.trim();
        let id = if !model.is_empty() {
            model
        } else if is_preset(command)
            && let Some(default) = command.strip_prefix("ollama run ")
        {
            // The built-in Ollama preset supplies its model on the command line.
            default
        } else {
            option
                .and_then(|cli| cli.default_model.as_deref())
                .unwrap_or_default()
                .trim()
        };
        if command == "agy" {
            // Antigravity sends the legacy suffix as a separate effort flag.
            strip_legacy_agy_effort_suffix(id).to_owned()
        } else {
            id.to_owned()
        }
    }

    pub(crate) fn label(&self) -> String {
        if self.using_openai() {
            let model = self.current.openai_model.trim();
            if !model.is_empty() {
                return model.into();
            }
            if let Some(provider) = self.active_api() {
                let name = provider.name.trim();
                if !name.is_empty() {
                    return name.into();
                }
                return tr(Brand::from_api_provider(
                    &provider.kind,
                    name,
                    &provider.base_url,
                    &provider.models,
                )
                .label())
                .into();
            }
            return tr("未选择模型").into();
        }
        let model = self.current.local_model.trim();
        if let Some(option) = self.selected_local() {
            if !model.is_empty() {
                return local_model_display_name(option, model).into();
            }
            if let Some(default_id) = option
                .default_model
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                return local_model_display_name(option, default_id).into();
            }
            return option.label.into();
        }
        if self.custom_command().is_some() {
            if !model.is_empty() {
                return model.into();
            }
            return tr("自定义命令").into();
        }
        if self.scanning {
            return tr("检测中").into();
        }
        if self.scan_failed {
            return tr("检测失败").into();
        }
        tr("未检测到本地 CLI").into()
    }

    pub(crate) fn active_provider_name(&self) -> String {
        if self.using_openai() {
            return self
                .active_api()
                .map(|provider| provider.name.trim().to_owned())
                .unwrap_or_default();
        }
        String::new()
    }

    pub(crate) fn active_brand(&self) -> Brand {
        if self.using_openai() {
            return self
                .active_api()
                .map(|provider| {
                    Brand::from_api_provider(
                        &provider.kind,
                        &provider.name,
                        &provider.base_url,
                        &provider.models,
                    )
                })
                .unwrap_or(Brand::OpenAi);
        }
        if self.custom_command().is_some() {
            return Brand::from_command(self.current.local_command.trim());
        }
        self.selected_local()
            .map(|option| Brand::from_command(option.command))
            .unwrap_or_default()
    }

    pub(crate) fn supports_images(&self) -> bool {
        if self.using_openai() {
            return self
                .active_api()
                .map(|provider| provider.multi_modal)
                .unwrap_or(self.current.openai_multi_modal);
        }
        self.selected_local().is_some()
            || self.custom_command().is_some_and(local_cli_supports_images)
    }

    pub(crate) fn supports_effort(&self) -> bool {
        !self.active_effort_levels().is_empty()
    }

    pub(crate) fn active_effort_levels(&self) -> Vec<String> {
        if self.using_openai() {
            return ["low", "medium", "high"]
                .into_iter()
                .map(str::to_owned)
                .collect();
        }
        let Some(option) = self.selected_local() else {
            return Vec::new();
        };
        let selected = self.current.local_model.trim();
        let effective_model = if !selected.is_empty() {
            selected
        } else {
            option.default_model.as_deref().unwrap_or_default().trim()
        };
        if !effective_model.is_empty()
            && let Some(model) = option
                .models
                .iter()
                .find(|model| model.id == effective_model)
            && let Some(levels) = &model.effort_levels
        {
            return levels.clone();
        }
        if option.command == "agy" && effective_model.is_empty() {
            return Vec::new();
        }
        if !option.supports_effort {
            return Vec::new();
        }
        if option.effort_levels.is_empty() {
            ["low", "medium", "high"]
                .into_iter()
                .map(str::to_owned)
                .collect()
        } else {
            option.effort_levels.clone()
        }
    }

    pub(crate) fn local_unavailable(&self) -> bool {
        !self.using_openai() && self.custom_command().is_none() && self.selected_local().is_none()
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
        if cx.global::<AiProviders>().saving {
            return;
        }
        let mut next = cx.global::<AiProviders>().current.clone();
        let form = &mut self.ai_settings;
        match choice {
            ProviderChoice::Local { command, model } => {
                form.mode_openai = false;
                form.command
                    .update(cx, |input, cx| input.set_value(command.clone(), window, cx));
                next.mode = "local".into();
                next.local_command = command;
                next.local_model = model.unwrap_or_default();
            }
            ProviderChoice::Api { provider_id, model } => {
                let provider = cx.global::<AiProviders>().provider_by_id(&provider_id);
                form.mode_openai = true;
                next.mode = "openai".into();
                next.openai_model = model.clone();
                next.active_provider_id = provider_id.clone();
                if let Some(provider) = provider {
                    next.openai_base_url = provider.base_url.clone();
                    next.openai_multi_modal = provider.multi_modal;
                    let mut models = Vec::new();
                    push_model(&mut models, &model);
                    for entry in &provider.models {
                        push_model(&mut models, entry);
                    }
                    next.openai_models = models;
                }
                if let Some(entry) = next
                    .providers
                    .iter_mut()
                    .find(|entry| entry.id == provider_id)
                    && !model.is_empty()
                    && !entry.models.iter().any(|existing| existing == &model)
                {
                    entry.models.insert(0, model);
                }
            }
        }
        self.persist_provider(next, None, None, window, cx);
    }

    pub(super) fn persist_provider(
        &mut self,
        next: AIProviderSettings,
        edited_id: Option<String>,
        model_window: Option<(String, Option<u64>)>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if cx.global::<AiProviders>().saving {
            return;
        }
        let close_editor = edited_id.is_some();
        cx.global_mut::<AiProviders>().saving = true;
        self.ai_settings.message = None;
        let store = self.config_store.clone();
        let window_edit = model_window.clone();
        let save = cx
            .background_spawn(async move { store.save_ai_provider_with_window(next, window_edit) });
        cx.spawn_in(window, async move |app, cx| {
            let result = save.await;
            // Finish the shared save even if the initiating window has closed.
            AsyncApp::update_global::<AiProviders, _>(cx, |providers, _| {
                providers.saving = false;
                if let Ok(saved) = &result {
                    if let Some((model, tokens)) = model_window {
                        providers
                            .context
                            .get_or_insert_default()
                            .set_model_window(&model, tokens);
                    }
                    if let Some(id) = edited_id {
                        *providers.edits.entry(id).or_default() += 1;
                    }
                    providers
                        .edits
                        .retain(|id, _| saved.providers.iter().any(|p| p.id == *id));
                    providers.current = saved.clone();
                }
            });
            let _ = app.update_in(cx, |app, window, cx| {
                if close_editor && let Some(draft) = &mut app.ai_settings.provider {
                    draft.saving = false;
                }
                match result {
                    Ok(_) => {
                        if close_editor {
                            app.dismiss_provider_dialog(window, cx);
                        }
                        if app.ai_settings.show_provider {
                            app.ai_settings
                                .show_result(AiFeedback::Success("模型服务已保存"), cx);
                        }
                        app.config_info.loaded_from_disk = true;
                    }
                    Err(err) => {
                        if close_editor && let Some(draft) = &mut app.ai_settings.provider {
                            draft.feedback = Some(AiFeedback::Error(err.to_string()));
                        } else {
                            app.ai_settings
                                .show_result(AiFeedback::Error(err.to_string()), cx);
                        }
                        window.push_notification(
                            crate::views::controls::error_notification(
                                crate::i18n::error(&err),
                                cx,
                            ),
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Persist the reasoning effort without requiring a window handle. Used by
    /// the model picker slider release and settings shortcuts.
    pub(crate) fn set_reasoning_effort(&mut self, effort: &str, cx: &mut Context<Self>) {
        if cx.global::<AiProviders>().saving {
            return;
        }
        let normalized = normalize_reasoning_effort(effort).unwrap_or_default();
        let mut next = cx.global::<AiProviders>().current.clone();
        if next.reasoning_effort == normalized {
            return;
        }
        next.reasoning_effort = normalized.to_owned();
        cx.global_mut::<AiProviders>().saving = true;
        let store = self.config_store.clone();
        let save = cx.background_spawn(async move { store.save_ai_provider(next) });
        cx.spawn(async move |app, cx| {
            let result = save.await;
            AsyncApp::update_global::<AiProviders, _>(cx, |providers, _| {
                providers.saving = false;
                if let Ok(saved) = &result {
                    providers.current = saved.clone();
                }
            });
            let _ = app.update(cx, |app, cx| {
                match result {
                    Ok(_) => app.config_info.loaded_from_disk = true,
                    Err(err) => app
                        .ai_settings
                        .show_result(AiFeedback::Error(err.to_string()), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Refresh models either for one API provider or for local CLI discovery
    /// (`None`). Used by the model picker refresh button.
    pub(crate) fn refresh_models(
        &mut self,
        provider_id: Option<String>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(provider_id) = provider_id else {
            AiProviders::refresh(cx);
            return;
        };
        let catalog = cx.global::<AiProviders>();
        if catalog.fetching_models || catalog.saving {
            return;
        }
        let Some(provider) = catalog.provider_by_id(&provider_id) else {
            return;
        };
        let revision = catalog.revision(&provider_id);
        let task = self
            .config_store
            .load_api_provider_by_id(&provider_id)
            .and_then(|stored| {
                let stored = stored
                    .filter(|entry| kun_core::config::same_api_endpoint(entry, &provider))
                    .ok_or_else(|| {
                        kun_core::CoreError::Validation("提供商配置已变化，请重新打开。".into())
                    })?;
                start_provider_models(stored)
            });
        let job = match task {
            Ok(job) => job,
            Err(err) => {
                cx.update_global::<AiProviders, _>(|catalog, cx| {
                    catalog.fetch_failure(err.to_string(), cx)
                });
                return;
            }
        };
        let catalog = cx.global_mut::<AiProviders>();
        catalog.fetching_models = true;
        catalog.clear_fetch_error();
        let store = self.config_store.clone();
        cx.spawn_in(window, async move |app, cx| {
            let result = job
                .await
                .map_err(|err| err.to_string())
                .and_then(|result| result.map_err(|err| err.to_string()));
            let mut next = None;
            AsyncApp::update_global::<AiProviders, _>(cx, |catalog, cx| {
                catalog.fetching_models = false;
                if catalog.saving
                    || catalog.revision(&provider_id) != revision
                    || catalog.provider_by_id(&provider_id).as_ref() != Some(&provider)
                {
                    return;
                }
                let models = match &result {
                    Ok(models) => models,
                    Err(message) => {
                        catalog.fetch_failure(message.clone(), cx);
                        return;
                    }
                };
                // Keep the saved default at the front when refreshing discovery.
                let default = provider
                    .models
                    .first()
                    .map(String::as_str)
                    .unwrap_or_default();
                let mut current = catalog.current.clone();
                if let Some(entry) = current.providers.iter_mut().find(|p| p.id == provider_id) {
                    entry.models = super::models_with_default(models, default);
                }
                if catalog.active_api_id().as_deref() == Some(&provider_id) {
                    current.openai_models =
                        super::models_with_default(models, &current.openai_model);
                }
                catalog.saving = true;
                next = Some(current);
            });
            let Some(next) = next else { return };
            let saved = cx
                .background_executor()
                .spawn(async move { store.save_ai_provider(next) })
                .await;
            AsyncApp::update_global::<AiProviders, _>(cx, |catalog, cx| {
                catalog.saving = false;
                match saved {
                    Ok(saved) => catalog.current = saved,
                    Err(err) => catalog.fetch_failure(err.to_string(), cx),
                }
            });
            let _ = app.update(cx, |app, cx| {
                if let Ok(models) = result
                    && cx.global::<AiProviders>().fetch_error.is_none()
                {
                    app.config_info.loaded_from_disk = true;
                    if app.ai_settings.show_provider {
                        app.ai_settings
                            .show_result(AiFeedback::Fetched(models.len()), cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(in crate::app) fn sync_ai_provider(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.config_info.state.settings.ai_context = super::context_settings(cx);
        if let Some(draft) = &mut self.ai_settings.provider {
            draft.check_revision(cx);
            if !draft.saving {
                draft.sync_model_window(window, cx);
            }
        }
        let saved = cx.global::<AiProviders>().current.clone();
        let old = self.config_info.state.settings.ai.clone();
        if old != saved {
            let form = &mut self.ai_settings;
            if old.local_command != saved.local_command
                && form.command.read(cx).value().trim() == old.local_command.trim()
            {
                form.command.update(cx, |input, cx| {
                    input.set_value(saved.local_command.clone(), window, cx)
                });
            }
            // A separate window may change the active service while a draft is open.
            // Never replace its fields or credentials with the newly active provider.
            if form.provider.is_none()
                && old.mode != saved.mode
                && !(self.current_tab == crate::app::MainTab::Settings
                    && self.settings_tab == crate::views::settings::SettingsTab::Ai)
            {
                form.mode_openai = saved.mode.trim().eq_ignore_ascii_case("openai");
            }
            self.config_info.state.settings.ai = saved;
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kun_core::ai::LocalCliModel;
    use std::time::Duration;

    #[gpui_kit::test]
    fn settings_feedback_restarts_without_resetting_the_form(cx: &mut gpui_kit::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let store = kun_core::ConfigStore::at(dir.path().join("config.json"));
        cx.update(|cx| {
            cx.set_global(crate::persistence::DesktopRuntime::with_config(store));
            cx.set_global(AiProviders::default());
            gpui_kit::init(cx);
        });
        let cx = cx.add_empty_window();
        let app = cx.update(|window, cx| {
            cx.new(|cx| {
                let mut app = KunTerminalApp::new(None, None, window, cx);
                app.current_tab = crate::app::MainTab::Settings;
                app
            })
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.new_provider_draft(window, cx);
                app.ai_settings.show_result(AiFeedback::Fetched(1), cx);
            });
        });
        cx.executor().advance_clock(Duration::from_secs(4));
        cx.update(|_, cx| {
            app.update(cx, |app, cx| {
                assert!(matches!(
                    app.ai_settings.message.as_deref(),
                    Some(AiFeedback::Fetched(1))
                ));
                app.ai_settings
                    .show_result(AiFeedback::Error("offline".into()), cx);
            });
        });
        cx.executor().advance_clock(Duration::from_millis(4_999));
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert!(matches!(
                app.read(cx).ai_settings.message.as_deref(),
                Some(AiFeedback::Error(_))
            ));
        });
        cx.executor().advance_clock(Duration::from_millis(1));
        cx.run_until_parked();
        cx.update(|_, cx| {
            let form = &app.read(cx).ai_settings;
            assert!(form.message.is_none());
            assert!(form.provider_editor_open());
        });
    }

    #[gpui_kit::test]
    fn catalog_errors_expire_independently_and_keep_scan_status(cx: &mut gpui_kit::TestAppContext) {
        cx.update(|cx| {
            cx.set_global(AiProviders::default());
            cx.update_global::<AiProviders, _>(|catalog, cx| {
                catalog.scan_failure("missing".into(), cx);
                catalog.fetch_failure("offline".into(), cx);
            });
        });
        cx.executor().advance_clock(Duration::from_secs(4));
        cx.update_global::<AiProviders, _>(|catalog, cx| {
            catalog.fetch_failure("offline".into(), cx);
        });
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        cx.update(|cx| {
            let catalog = cx.global::<AiProviders>();
            assert!(catalog.scan_failed);
            assert!(catalog.scan_error.is_none());
            assert_eq!(catalog.fetch_error.as_deref(), Some("offline"));
        });
        cx.executor().advance_clock(Duration::from_secs(4));
        cx.run_until_parked();
        cx.update(|cx| assert!(cx.global::<AiProviders>().fetch_error.is_none()));
    }

    fn local_option(command: &'static str, label: &'static str) -> LocalCliOption {
        let supports_effort = command == "codex" || command == "claude";
        LocalCliOption {
            label,
            command,
            path: Some("bin/tool".into()),
            default_model: None,
            default_effort: None,
            models: vec![LocalCliModel {
                id: "model-a".into(),
                label: "Model A".into(),
                effort_levels: None,
            }],
            effort_levels: if supports_effort {
                ["low", "medium", "high", "xhigh", "max"]
                    .into_iter()
                    .map(str::to_owned)
                    .collect()
            } else {
                Vec::new()
            },
            supports_effort,
        }
    }

    #[test]
    fn sidebar_follows_discovery_without_overwriting_the_saved_command() {
        let mut providers = AiProviders::default();
        providers.current.local_command = "codex".into();
        assert!(providers.local_unavailable());
        providers.local = vec![
            local_option("codex", "Codex"),
            local_option("claude", "Claude"),
        ];
        providers.local[0].path = None;
        assert_eq!(providers.label(), "Claude");
        assert!(!providers.local_unavailable());
        assert!(providers.supports_images());
        assert_eq!(providers.current.local_command, "codex");
        providers.local[0].path = Some("bin/codex".into());
        assert_eq!(providers.label(), "Codex");
        providers.current.local_model = "gpt-5.4".into();
        assert_eq!(providers.label(), "gpt-5.4");
        providers.current.local_command = "my-tool --model personal".into();
        assert_eq!(providers.custom_command(), Some("my-tool --model personal"));
        assert!(providers.selected_local().is_none());
        assert!(!providers.local_unavailable());
        assert!(!providers.supports_images());
    }

    #[test]
    fn legacy_configuration_is_presented_as_one_virtual_provider() {
        let mut providers = AiProviders::default();
        providers.current.mode = " OpenAI ".into();
        providers.current.openai_model = "selected".into();
        providers.current.openai_models = vec!["other, selected".into(), " \nthird\nother".into()];
        assert_eq!(providers.label(), "selected");
        assert_eq!(providers.models(), ["selected", "other", "third"]);
        assert_eq!(
            providers.active_api_id().as_deref(),
            Some(DEFAULT_PROVIDER_ID)
        );
        let entries = providers.api_providers();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].models, ["selected", "other", "third"]);
    }

    #[test]
    fn api_providers_select_the_active_models_and_brand() {
        let mut providers = AiProviders::default();
        providers.current.mode = "openai".into();
        providers.current.openai_model = "deepseek-reasoner".into();
        providers.current.providers = vec![
            AiApiProvider {
                id: "p-ds".into(),
                name: "Work".into(),
                kind: "deepseek".into(),
                base_url: "https://api.deepseek.com".into(),
                api_key: String::new(),
                models: vec!["deepseek-chat".into()],
                multi_modal: false,
                ..Default::default()
            },
            AiApiProvider {
                id: "p-openai".into(),
                name: "OpenAI".into(),
                kind: "openai".into(),
                base_url: "https://api.openai.com".into(),
                api_key: String::new(),
                models: vec!["gpt-4o".into()],
                multi_modal: true,
                ..Default::default()
            },
        ];
        providers.current.active_provider_id = "p-ds".into();
        assert_eq!(providers.active_api_id().as_deref(), Some("p-ds"));
        assert_eq!(providers.models(), ["deepseek-reasoner", "deepseek-chat"]);
        assert_eq!(providers.active_brand(), Brand::DeepSeek);
        assert!(!providers.supports_images());
        providers.current.active_provider_id = "p-openai".into();
        providers.current.openai_model = "gpt-4o".into();
        assert_eq!(providers.active_brand(), Brand::OpenAi);
        assert!(providers.supports_images());
        assert_eq!(providers.models(), ["gpt-4o"]);
    }

    #[test]
    fn local_effort_support_depends_on_the_selected_cli() {
        let mut providers = AiProviders::default();
        providers.current.mode = "local".into();
        providers.current.local_command = "codex".into();
        providers.local = vec![
            local_option("codex", "Codex"),
            local_option("gemini", "Gemini"),
        ];
        assert!(providers.supports_effort());
        providers.current.local_command = "gemini".into();
        assert!(!providers.supports_effort());
        providers.current.mode = "openai".into();
        assert!(providers.supports_effort());
    }

    #[test]
    fn legacy_deepseek_endpoint_resolves_deepseek_brand_and_name() {
        let mut providers = AiProviders::default();
        providers.current.mode = "openai".into();
        providers.current.openai_base_url = "https://api.deepseek.com".into();
        providers.current.openai_model = "deepseek-v4-flash".into();
        providers.current.openai_models = vec!["deepseek-v4-flash".into()];
        let entries = providers.api_providers();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "DeepSeek");
        assert_eq!(entries[0].kind, "deepseek");
        assert_eq!(providers.active_brand(), Brand::DeepSeek);
    }

    #[test]
    fn active_effort_levels_respect_per_model_restrictions() {
        let mut providers = AiProviders::default();
        providers.current.mode = "local".into();
        providers.current.local_command = "agy".into();
        providers.local = vec![LocalCliOption {
            label: "Antigravity",
            command: "agy",
            path: Some("bin/agy".into()),
            default_model: None,
            default_effort: None,
            models: vec![
                LocalCliModel {
                    id: "gemini-pro-orchestrator-neon".into(),
                    label: "Orchestrator (Neon)".into(),
                    effort_levels: Some(Vec::new()),
                },
                LocalCliModel {
                    id: "claude-sonnet-5-5".into(),
                    label: "Claude Sonnet 5.5".into(),
                    effort_levels: Some(vec!["low".into(), "medium".into(), "high".into()]),
                },
            ],
            effort_levels: vec!["low".into(), "medium".into(), "high".into(), "xhigh".into()],
            supports_effort: true,
        }];
        assert!(!providers.supports_effort());
        assert!(providers.active_effort_levels().is_empty());

        providers.current.local_model = "gemini-pro-orchestrator-neon".into();
        assert!(!providers.supports_effort());

        providers.current.local_model = "claude-sonnet-5-5".into();
        assert!(providers.supports_effort());
        assert_eq!(
            providers.active_effort_levels(),
            vec!["low", "medium", "high"]
        );
    }

    #[test]
    fn label_resolves_friendly_display_name_for_local_models() {
        let mut providers = AiProviders::default();
        providers.current.mode = "local".into();
        providers.current.local_command = "agy".into();
        providers.current.local_model = "gemini-pro-orchestrator-neon".into();
        providers.local = vec![
            LocalCliOption {
                label: "Antigravity",
                command: "agy",
                path: Some("bin/agy".into()),
                default_model: None,
                default_effort: None,
                models: vec![
                    LocalCliModel {
                        id: "gemini-4-neon".into(),
                        label: "Gemini 4 Neon".into(),
                        effort_levels: Some(
                            ["low", "medium", "high", "xhigh"]
                                .into_iter()
                                .map(str::to_owned)
                                .collect(),
                        ),
                    },
                    LocalCliModel {
                        id: "gemini-pro-orchestrator-neon".into(),
                        label: "Orchestrator (Neon)".into(),
                        effort_levels: Some(Vec::new()),
                    },
                ],
                effort_levels: vec!["low".into(), "medium".into(), "high".into(), "xhigh".into()],
                supports_effort: true,
            },
            LocalCliOption {
                label: "Codex",
                command: "codex",
                path: Some("bin/codex".into()),
                default_model: Some("gpt-6.2-sol".into()),
                default_effort: None,
                models: vec![LocalCliModel {
                    id: "gpt-6.2-sol".into(),
                    label: "GPT-6.2-Sol".into(),
                    effort_levels: Some(vec!["low".into(), "medium".into(), "high".into()]),
                }],
                effort_levels: vec!["low".into(), "medium".into(), "high".into()],
                supports_effort: true,
            },
        ];

        assert_eq!(providers.label(), "Orchestrator (Neon)");

        providers.current.local_model = "gemini-4-neon-high".into();
        assert_eq!(providers.label(), "Gemini 4 Neon");
        assert_eq!(providers.context_model_name(), "gemini-4-neon");

        providers.local[0].default_model = Some("gemini-4-neon-medium".into());
        providers.current.local_model.clear();
        assert_eq!(providers.context_model_name(), "gemini-4-neon");

        providers.current.local_command = "codex".into();
        providers.current.local_model = String::new();
        assert_eq!(providers.label(), "GPT-6.2-Sol");
        assert_eq!(providers.context_model_name(), "gpt-6.2-sol");
    }

    #[test]
    fn context_uses_the_builtin_ollama_model_without_parsing_custom_commands() {
        let mut providers = AiProviders::default();
        providers.current.mode = "local".into();
        providers.current.local_command = "ollama run qwen2.5-coder:7b".into();
        assert_eq!(providers.context_model_name(), "qwen2.5-coder:7b");
        providers.current.local_model = "custom-high".into();
        assert_eq!(providers.context_model_name(), "custom-high");
        providers.current.local_model.clear();
        providers.current.local_command = "ollama run custom --other-flag".into();
        assert_eq!(providers.context_model_name(), "");
        providers.current.mode = "openai".into();
        providers.current.openai_model = "api-high".into();
        assert_eq!(providers.context_model_name(), "api-high");
    }
}
