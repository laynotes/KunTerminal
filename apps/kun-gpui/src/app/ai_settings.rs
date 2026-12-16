mod providers;

pub(crate) use providers::{
    AiProviders, ProviderChoice, local_model_display_name, strip_legacy_agy_effort_suffix,
};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button as NativeButton, ButtonVariants};
use gpui_kit::component::input::{
    Editor, EditorState, Input, InputContentType, InputEvent, InputState,
};
use gpui_kit::component::{Disableable, Icon, Selectable, Sizable};
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, FontWeight, PromptLevel, Role, SharedString,
    WeakEntity, Window, div, prelude::*, px,
};
use kun_core::ConfigLoadResult;
use kun_core::ai::{LOCAL_CLI_PRESETS, preferred_local_cli, start_fetch_models};
use kun_core::config::AiCollection;
use kun_proto::{AIProviderSettings, AiApiProvider};
use serde_json::{Value, json};
use uuid::Uuid;

use super::KunTerminalApp;
use crate::brand::Brand;
use crate::i18n::tr;
use crate::theme::KunTheme;
use crate::views::controls::{
    self, Button, compact_button, enter_feedback, icon_button, icon_tile, list_button,
    toggle_button,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Asset {
    Skill,
    Knowledge,
    Memory,
}

impl Asset {
    fn label(self) -> &'static str {
        match self {
            Self::Skill => tr("自定义技能"),
            Self::Knowledge => tr("知识文档"),
            Self::Memory => tr("主机记忆"),
        }
    }

    fn collection(self) -> AiCollection {
        match self {
            Self::Skill => AiCollection::Skills,
            Self::Knowledge => AiCollection::Knowledge,
            Self::Memory => AiCollection::ServerMemory,
        }
    }
    fn records(self, state: &ConfigLoadResult) -> &[Value] {
        match self {
            Self::Skill => &state.state.custom_ai_skills,
            Self::Knowledge => &state.state.ai_knowledge_documents,
            Self::Memory => &state.state.ai_server_memories,
        }
    }
    fn key(self) -> &'static str {
        if self == Self::Memory {
            "connectionId"
        } else {
            "id"
        }
    }
    fn title(self) -> &'static str {
        match self {
            Self::Skill => "name",
            Self::Knowledge => "title",
            Self::Memory => "connectionId",
        }
    }
}

enum AiFeedback {
    Success(&'static str),
    Fetched(usize),
    FoundCli(std::path::PathBuf),
    Error(String),
}

impl AiFeedback {
    fn text(&self) -> String {
        match self {
            Self::Success(label) => tr(label).to_owned(),
            Self::Fetched(count) if crate::i18n::english() => format!("Fetched {count} models"),
            Self::Fetched(count) => format!("已拉取 {count} 个模型"),
            Self::FoundCli(path) => format!("{} {}", tr("已找到本地 CLI"), path.display()),
            Self::Error(message) => crate::i18n::error(message),
        }
    }
}

pub(crate) struct AiSettingsUi {
    mode_openai: bool,
    images: bool,
    base_url: Entity<InputState>,
    model: Entity<InputState>,
    key: Entity<InputState>,
    command: Entity<InputState>,
    detecting_cli: bool,
    provider_name: Entity<InputState>,
    provider_kind: String,
    provider_id: String,
    provider_active: bool,
    provider_models: Vec<String>,
    fetching_models: bool,
    fetch_error: Option<String>,
    asset: Asset,
    entry_id: Option<String>,
    name: Entity<InputState>,
    text: Entity<EditorState>,
    message: Option<AiFeedback>,
    pub(super) show_provider: bool,
    editing_asset: bool,
}

fn brand_defaults(brand: Brand) -> (&'static str, &'static str, &'static str) {
    match brand {
        Brand::OpenAi => ("openai", "OpenAI", "https://api.openai.com"),
        Brand::Anthropic => ("anthropic", "Anthropic", ""),
        Brand::Antigravity => ("antigravity", "Antigravity", ""),
        Brand::Gemini => (
            "gemini",
            "Gemini",
            "https://generativelanguage.googleapis.com/v1beta/openai",
        ),
        Brand::DeepSeek => ("deepseek", "DeepSeek", "https://api.deepseek.com"),
        Brand::Ollama => ("ollama", "Ollama", "http://localhost:11434/v1"),
        Brand::Custom => ("custom", "自定义", ""),
    }
}

fn is_preset_name(name: &str) -> bool {
    matches!(
        name.trim(),
        "OpenAI"
            | "DeepSeek"
            | "Gemini"
            | "Ollama"
            | "Anthropic"
            | "Antigravity"
            | "自定义"
            | "Custom"
    )
}

fn is_preset_base(url: &str) -> bool {
    let url = url.trim();
    Brand::PRESETS
        .iter()
        .any(|brand| !brand_defaults(*brand).2.is_empty() && brand_defaults(*brand).2 == url)
}

fn merge_model(models: &mut Vec<String>, raw: &str) {
    for model in raw.split([',', '\n']).map(str::trim) {
        if !model.is_empty() && !models.iter().any(|existing| existing == model) {
            models.push(model.to_owned());
        }
    }
}

fn models_with_default(entries: &[String], default_model: &str) -> Vec<String> {
    let mut models = Vec::new();
    let default_model = default_model.trim();
    if !default_model.is_empty() {
        merge_model(&mut models, default_model);
    }
    for entry in entries {
        merge_model(&mut models, entry);
    }
    models
}

impl AiSettingsUi {
    pub(super) fn new(
        settings: &AIProviderSettings,
        window: &mut Window,
        cx: &mut Context<KunTerminalApp>,
    ) -> Self {
        let catalog = AiProviders {
            current: settings.clone(),
            ..Default::default()
        };
        let active_id = catalog.active_api_id();
        let provider = active_id
            .as_deref()
            .and_then(|id| catalog.provider_by_id(id))
            .or_else(|| catalog.api_providers().into_iter().next())
            .unwrap_or_else(|| AiApiProvider {
                id: providers::DEFAULT_PROVIDER_ID.into(),
                name: "OpenAI".into(),
                kind: "openai".into(),
                ..Default::default()
            });
        let active = active_id.as_deref() == Some(provider.id.as_str());
        let initial_model = if active {
            settings.openai_model.clone()
        } else {
            provider.models.first().cloned().unwrap_or_default()
        };
        let mut create = |value: String, placeholder: &'static str| {
            let field = cx.new(|cx| InputState::new(window, cx).default_value(value));
            crate::i18n::placeholder(&field, placeholder, window, cx);
            field
        };
        let base_url = create(provider.base_url.clone(), "https://api.openai.com");
        let model = create(initial_model, "模型");
        let key = create(String::new(), "API 密钥（留空保留已保存的密钥）");
        let command = create(
            settings.local_command.clone(),
            "留空自动检测，也可填写工具名或命令",
        );
        let provider_name = create(provider.name.clone(), "提供商名称");
        let name = create(String::new(), "名称或连接 ID");
        let text = cx.new(|cx| EditorState::new(window, cx));
        for field in [&base_url, &model, &key, &name, &provider_name] {
            cx.subscribe(field, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            })
            .detach();
        }
        cx.subscribe(&command, |app, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                app.ai_settings.message = None;
                cx.notify();
            }
        })
        .detach();
        cx.observe(&text, |_, _, cx| cx.notify()).detach();
        Self {
            mode_openai: settings.mode.trim().eq_ignore_ascii_case("openai"),
            images: provider.multi_modal,
            base_url,
            model,
            key,
            command,
            detecting_cli: false,
            provider_name,
            provider_kind: if provider.kind.trim().is_empty() {
                "openai".into()
            } else {
                provider.kind.clone()
            },
            provider_id: provider.id.clone(),
            provider_active: active,
            provider_models: provider.models.clone(),
            fetching_models: false,
            fetch_error: None,
            asset: Asset::Skill,
            entry_id: None,
            name,
            text,
            message: None,
            show_provider: true,
            editing_asset: false,
        }
    }

    fn load_provider_fields(
        &mut self,
        provider: &AiApiProvider,
        active: bool,
        active_model: &str,
        window: &mut Window,
        cx: &mut Context<KunTerminalApp>,
    ) {
        self.provider_id = provider.id.clone();
        self.provider_kind = if provider.kind.trim().is_empty() {
            "openai".into()
        } else {
            provider.kind.clone()
        };
        self.provider_name.update(cx, |input, cx| {
            input.set_value(provider.name.clone(), window, cx)
        });
        self.base_url.update(cx, |input, cx| {
            input.set_value(provider.base_url.clone(), window, cx)
        });
        self.key
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.images = provider.multi_modal;
        let model = if active {
            active_model.to_owned()
        } else {
            provider.models.first().cloned().unwrap_or_default()
        };
        self.model
            .update(cx, |input, cx| input.set_value(model.clone(), window, cx));
        self.provider_models = models_with_default(&provider.models, &model);
        self.provider_active = active;
        self.fetching_models = false;
        self.fetch_error = None;
    }

    pub(super) fn sync_provider_editor(
        &mut self,
        active_changed: bool,
        _window: &mut Window,
        cx: &mut Context<KunTerminalApp>,
    ) {
        let (provider, active_id) = {
            let catalog = cx.global::<AiProviders>();
            (
                catalog.provider_by_id(&self.provider_id),
                catalog.active_api_id(),
            )
        };
        let Some(provider) = provider else {
            return;
        };
        let active = active_id.as_deref() == Some(provider.id.as_str());
        if active_changed {
            self.provider_active = active;
        }
        if !self.fetching_models {
            let model = self.model.read(cx).value().trim().to_owned();
            self.provider_models = models_with_default(&provider.models, &model);
        }
    }
}

impl KunTerminalApp {
    pub(crate) fn reload_ai_provider_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (provider, active_id, active_model, mode_openai) = {
            let catalog = cx.global::<AiProviders>();
            (
                catalog.active_api(),
                catalog.active_api_id(),
                catalog.current.openai_model.clone(),
                catalog.using_openai(),
            )
        };
        if let Some(provider) = provider {
            let active = active_id.as_deref() == Some(provider.id.as_str());
            self.ai_settings
                .load_provider_fields(&provider, active, &active_model, window, cx);
        }
        self.ai_settings.mode_openai = mode_openai;
        self.ai_settings.message = None;
    }

    fn detect_local_cli(&mut self, window: &Window, cx: &mut Context<Self>) {
        let form = &mut self.ai_settings;
        if form.detecting_cli {
            return;
        }
        let command = form.command.read(cx).value().trim().to_owned();
        let job = match kun_core::ai::start_cli_detection(command.clone()) {
            Ok(job) => job,
            Err(err) => {
                form.message = Some(AiFeedback::Error(err.to_string()));
                cx.notify();
                return;
            }
        };
        form.detecting_cli = true;
        form.message = None;
        cx.notify();
        cx.spawn_in(window, async move |app, cx| {
            let result = job
                .await
                .map_err(|err| err.to_string())
                .and_then(|result| result.map_err(|err| err.to_string()));
            let _ = app.update_in(cx, |app, window, cx| {
                let form = &mut app.ai_settings;
                form.detecting_cli = false;
                if form.show_provider
                    && !form.mode_openai
                    && form.command.read(cx).value().trim() == command
                {
                    form.message = Some(match result {
                        Ok(path) => AiFeedback::FoundCli(path),
                        Err(message) => AiFeedback::Error(message),
                    });
                }
                cx.notify();
                window.refresh();
            });
        })
        .detach();
    }

    fn save_ai_provider(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.ai_settings.mode_openai {
            self.save_api_provider(window, cx);
            return;
        }
        let command = self.ai_settings.command.read(cx).value().trim().to_owned();
        let mut next = cx.global::<AiProviders>().current.clone();
        next.mode = "local".into();
        if next.local_command != command {
            next.local_model.clear();
        }
        next.local_command = command;
        self.persist_provider(next, false, window, cx);
    }

    fn apply_provider_preset(&mut self, brand: Brand, window: &mut Window, cx: &mut Context<Self>) {
        let (kind, name, base) = brand_defaults(brand);
        let form = &mut self.ai_settings;
        form.provider_kind = kind.into();
        let current_name = form.provider_name.read(cx).value().trim().to_owned();
        if current_name.is_empty() || is_preset_name(&current_name) {
            let name = tr(name).to_owned();
            form.provider_name
                .update(cx, |input, cx| input.set_value(name, window, cx));
        }
        let current_base = form.base_url.read(cx).value().trim().to_owned();
        if current_base.is_empty() || is_preset_base(&current_base) || brand == Brand::Custom {
            let base = if brand == Brand::Custom {
                String::new()
            } else {
                base.to_owned()
            };
            form.base_url
                .update(cx, |input, cx| input.set_value(base, window, cx));
        }
        form.fetch_error = None;
        form.message = None;
        cx.notify();
    }

    fn new_provider_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let form = &mut self.ai_settings;
        form.provider_id = Uuid::new_v4().to_string();
        form.provider_kind = "openai".into();
        form.provider_name
            .update(cx, |input, cx| input.set_value("OpenAI", window, cx));
        form.base_url.update(cx, |input, cx| {
            input.set_value("https://api.openai.com", window, cx)
        });
        form.key
            .update(cx, |input, cx| input.set_value("", window, cx));
        form.model
            .update(cx, |input, cx| input.set_value("", window, cx));
        form.images = false;
        form.provider_models.clear();
        form.provider_active = true;
        form.fetching_models = false;
        form.fetch_error = None;
        form.message = None;
        cx.notify();
    }

    fn edit_provider(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.ai_settings.provider_id == id {
            return;
        }
        let (provider, active_id, active_model) = {
            let catalog = cx.global::<AiProviders>();
            (
                catalog.provider_by_id(&id),
                catalog.active_api_id(),
                catalog.current.openai_model.clone(),
            )
        };
        if let Some(provider) = provider {
            let active = active_id.as_deref() == Some(provider.id.as_str());
            self.ai_settings
                .load_provider_fields(&provider, active, &active_model, window, cx);
            self.ai_settings.message = None;
            cx.notify();
        }
    }

    fn save_api_provider(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let form = &self.ai_settings;
        let saved = cx.global::<AiProviders>().current.clone();
        let brand = Brand::from_kind(&form.provider_kind);
        let mut name = form.provider_name.read(cx).value().trim().to_owned();
        if name.is_empty() {
            name = tr(brand.label()).to_owned();
        }
        let kind = if form.provider_kind.trim().is_empty() {
            brand_defaults(brand).0.to_owned()
        } else {
            form.provider_kind.trim().to_owned()
        };
        let base_url = form.base_url.read(cx).value().trim().to_owned();
        let api_key = form.key.read(cx).value().trim().to_owned();
        let mut models = Vec::new();
        for entry in &form.provider_models {
            merge_model(&mut models, entry);
        }
        let mut model = form.model.read(cx).value().trim().to_owned();
        if model.is_empty() {
            model = models.first().cloned().unwrap_or_default();
        }
        models = models_with_default(&models, &model);
        let entry = AiApiProvider {
            id: form.provider_id.clone(),
            name,
            kind,
            base_url,
            api_key,
            models: models.clone(),
            multi_modal: form.images,
        };
        let mut next = saved;
        if let Some(existing) = next.providers.iter_mut().find(|item| item.id == entry.id) {
            *existing = entry.clone();
        } else {
            next.providers.push(entry.clone());
        }
        let active = form.provider_active;
        if active {
            next.active_provider_id = entry.id.clone();
            next.mode = "openai".into();
            next.openai_base_url = entry.base_url.clone();
            next.openai_model = model;
            next.openai_models = entry.models.clone();
            next.openai_multi_modal = entry.multi_modal;
        } else if next.active_provider_id.trim().is_empty()
            || !next
                .providers
                .iter()
                .any(|item| item.id == next.active_provider_id)
        {
            next.active_provider_id = entry.id.clone();
            if next.providers.len() == 1 && next.mode.trim().is_empty() {
                next.mode = "openai".into();
            }
        }
        self.persist_provider(next, true, window, cx);
    }

    fn fetch_models_for_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.ai_settings.fetching_models || cx.global::<AiProviders>().saving {
            return;
        }
        let store = self.config_store.clone();
        let provider_id = self.ai_settings.provider_id.clone();
        let base_url = self.ai_settings.base_url.read(cx).value().trim().to_owned();
        let mut key = self.ai_settings.key.read(cx).value().trim().to_owned();
        if key.is_empty() {
            if let Ok(Some(saved)) = store.load_api_provider_by_id(&provider_id) {
                key = saved.api_key;
            }
        }
        let job = match start_fetch_models(base_url, key) {
            Ok(job) => job,
            Err(err) => {
                let message = err.to_string();
                let form = &mut self.ai_settings;
                form.fetch_error = Some(message.clone());
                form.message = Some(AiFeedback::Error(message));
                cx.notify();
                return;
            }
        };
        let current_model = self.ai_settings.model.read(cx).value().trim().to_owned();
        let form = &mut self.ai_settings;
        form.fetching_models = true;
        form.fetch_error = None;
        form.message = None;
        cx.notify();
        cx.spawn_in(window, async move |app, cx| {
            let result = job
                .await
                .map_err(|err| err.to_string())
                .and_then(|result| result.map_err(|err| err.to_string()));
            let _ = app.update_in(cx, |app, window, cx| {
                let form = &mut app.ai_settings;
                form.fetching_models = false;
                match result {
                    Ok(models) => {
                        let mut merged = Vec::new();
                        if !current_model.is_empty() {
                            merge_model(&mut merged, &current_model);
                        }
                        for model in &models {
                            merge_model(&mut merged, model);
                        }
                        form.provider_models = merged;
                        if form.model.read(cx).value().trim().is_empty() {
                            if let Some(first) = models.first() {
                                form.model.update(cx, |input, cx| {
                                    input.set_value(first.clone(), window, cx)
                                });
                            }
                        }
                        form.fetch_error = None;
                        form.message = Some(AiFeedback::Fetched(models.len()));
                    }
                    Err(message) => {
                        form.fetch_error = Some(message.clone());
                        form.message = Some(AiFeedback::Error(message));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn confirm_delete_provider(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.ai_settings.provider_id.clone();
        let Some(provider) = cx
            .global::<AiProviders>()
            .current
            .providers
            .iter()
            .find(|item| item.id == id)
            .cloned()
        else {
            return;
        };
        let title = if provider.name.trim().is_empty() {
            provider.kind.clone()
        } else {
            provider.name.clone()
        };
        let answer = window.prompt(
            PromptLevel::Warning,
            tr("删除提供商？"),
            Some(&title),
            &[tr("取消"), tr("删除")],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if answer.await.ok() == Some(1) {
                let _ = this.update_in(cx, |app, window, cx| {
                    if app.ai_settings.provider_id == id {
                        app.delete_api_provider(&id, window, cx);
                    }
                });
            }
        })
        .detach();
    }

    fn delete_api_provider(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let mut next = cx.global::<AiProviders>().current.clone();
        let before = next.providers.len();
        next.providers.retain(|item| item.id != id);
        if next.providers.len() == before {
            return;
        }
        if next.active_provider_id == id {
            if let Some(first) = next.providers.first().cloned() {
                next.active_provider_id = first.id.clone();
                next.openai_base_url = first.base_url.clone();
                next.openai_multi_modal = first.multi_modal;
                next.openai_models = first.models.clone();
                if !first.models.contains(&next.openai_model) {
                    next.openai_model = first.models.first().cloned().unwrap_or_default();
                }
            } else {
                next.active_provider_id.clear();
            }
        }
        let (provider, active_id) = if next.providers.is_empty() {
            let mut catalog = AiProviders {
                current: next.clone(),
                ..Default::default()
            };
            catalog.current.providers.clear();
            (catalog.api_providers().into_iter().next(), None)
        } else {
            let active_id = (!next.active_provider_id.trim().is_empty())
                .then(|| next.active_provider_id.clone());
            let provider = active_id
                .as_deref()
                .and_then(|active| next.providers.iter().find(|item| item.id == active))
                .cloned()
                .or_else(|| next.providers.first().cloned());
            (provider, active_id)
        };
        if let Some(provider) = provider {
            let active =
                next.providers.is_empty() || active_id.as_deref() == Some(provider.id.as_str());
            let model = next.openai_model.clone();
            self.ai_settings
                .load_provider_fields(&provider, active, &model, window, cx);
        }
        self.persist_provider(next, false, window, cx);
    }

    fn select_asset(
        &mut self,
        asset: Asset,
        record: Option<Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ai_settings.asset = asset;
        self.ai_settings.editing_asset = true;
        self.ai_settings.entry_id = record
            .as_ref()
            .and_then(|value| value[asset.key()].as_str())
            .map(str::to_owned);
        let name = record
            .as_ref()
            .and_then(|value| value[asset.title()].as_str())
            .unwrap_or_default()
            .to_owned();
        let text = record
            .as_ref()
            .and_then(|value| match asset {
                Asset::Skill => value["instructions"].as_str().map(str::to_owned),
                Asset::Knowledge => value["content"].as_str().map(str::to_owned),
                Asset::Memory => value["facts"].as_object().map(|facts| {
                    facts
                        .iter()
                        .map(|(key, value)| {
                            format!("{key}: {}", value.as_str().unwrap_or_default())
                        })
                        .collect::<Vec<_>>()
                        .join("\n")
                }),
            })
            .unwrap_or_default();
        self.ai_settings
            .name
            .update(cx, |input, cx| input.set_value(name, window, cx));
        self.ai_settings
            .text
            .update(cx, |input, cx| input.set_value(text, window, cx));
        self.ai_settings.message = None;
        cx.notify();
    }

    fn save_asset(&mut self, delete: bool, window: &mut Window, cx: &mut Context<Self>) {
        let state = &self.ai_settings;
        let asset = state.asset;
        let name = state.name.read(cx).value().trim().to_owned();
        let text = kun_core::ai::redact(&state.text.read(cx).value());
        if !delete && (name.is_empty() || text.trim().is_empty()) {
            self.ai_settings.message = Some(AiFeedback::Error("请填写名称和内容。".into()));
            cx.notify();
            return;
        }
        let mut id = state
            .entry_id
            .clone()
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        if asset == Asset::Memory && !delete {
            id = self
                .config_info
                .state
                .connections
                .iter()
                .find(|profile| profile.id == name || profile.name == name)
                .map(|profile| profile.id.clone())
                .unwrap_or(name.clone());
        }
        let stamp = jiff::Timestamp::now().to_string();
        let saved = match asset {
            Asset::Skill => json!({"id":id, "name":name, "instructions":text, "updatedAt":stamp}),
            Asset::Knowledge => json!({"id":id, "title":name, "content":text, "updatedAt":stamp}),
            Asset::Memory => {
                json!({"connectionId":id, "host":name, "facts":{"notes":text}, "updatedAt":stamp})
            }
        };
        match self
            .config_store
            .update_ai_records(asset.collection(), |records| {
                let existing = records
                    .iter()
                    .position(|value| value[asset.key()].as_str() == Some(id.as_str()));
                if delete {
                    if let Some(index) = existing {
                        records.remove(index);
                    }
                } else if let Some(index) = existing {
                    records[index] = saved.clone();
                } else {
                    records.push(saved.clone());
                }
            }) {
            Ok(()) => {
                self.config_info = self.config_store.load_readonly();
                cx.global_mut::<AiProviders>().skills = providers::skill_names(&self.config_info);
                self.select_asset(asset, (!delete).then_some(saved), window, cx);
                self.ai_settings.editing_asset = !delete;
                self.ai_settings.message = Some(AiFeedback::Success(if delete {
                    "已删除条目"
                } else {
                    "已保存条目"
                }));
            }
            Err(err) => self.ai_settings.message = Some(AiFeedback::Error(err.to_string())),
        }
        cx.notify();
    }
}

impl KunTerminalApp {
    fn confirm_delete_ai_asset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.ai_settings.entry_id.clone() else {
            return;
        };
        let title = self.ai_settings.name.read(cx).value().to_string();
        let asset = self.ai_settings.asset;
        let answer = window.prompt(
            PromptLevel::Warning,
            tr("删除条目？"),
            Some(&title),
            &[tr("取消"), tr("删除")],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if answer.await.ok() == Some(1) {
                let _ = this.update_in(cx, |app, window, cx| {
                    if app.ai_settings.asset == asset
                        && app.ai_settings.entry_id.as_ref() == Some(&id)
                    {
                        app.save_asset(true, window, cx);
                    }
                });
            }
        })
        .detach();
    }
}

pub(crate) fn render_ai_settings(
    form: &AiSettingsUi,
    info: &ConfigLoadResult,
    app: WeakEntity<KunTerminalApp>,
    theme: &KunTheme,
    cx: &App,
) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .min_w_0()
        .child(
            div()
                .flex()
                .items_center()
                .flex_wrap()
                .gap(px(5.0))
                .child(tab(
                    "ai-settings-provider",
                    tr("模型服务"),
                    IconName::Bot,
                    form.show_provider,
                    &app,
                    theme,
                    |app, _, cx| {
                        app.ai_settings.show_provider = true;
                        app.ai_settings.message = None;
                        cx.notify();
                    },
                ))
                .children(
                    [Asset::Skill, Asset::Knowledge, Asset::Memory].map(|asset| {
                        let icon = match asset {
                            Asset::Skill => IconName::Zap,
                            Asset::Knowledge => IconName::BookOpen,
                            Asset::Memory => IconName::Server,
                        };
                        tab(
                            asset.label(),
                            asset.label(),
                            icon,
                            !form.show_provider && form.asset == asset,
                            &app,
                            theme,
                            move |app, _, cx| {
                                if app.ai_settings.asset != asset {
                                    app.ai_settings.editing_asset = false;
                                    app.ai_settings.entry_id = None;
                                    app.ai_settings.asset = asset;
                                }
                                app.ai_settings.show_provider = false;
                                app.ai_settings.message = None;
                                cx.notify();
                            },
                        )
                    }),
                ),
        )
        .child(if form.show_provider {
            render_provider(form, &app, theme, cx)
        } else {
            render_assets(form, info, &app, theme, cx)
        })
        .children(form.message.as_ref().map(|message| {
            let text = message.text();
            let success = !matches!(message, AiFeedback::Error(_));
            enter_feedback(
                div()
                    .id("ai-settings-feedback")
                    .role(Role::Status)
                    .aria_label(text.clone())
                    .flex()
                    .items_start()
                    .gap(px(6.0))
                    .px(px(10.0))
                    .py(px(7.0))
                    .text_xs()
                    .rounded(px(5.0))
                    .bg(if success {
                        theme.primary_soft
                    } else {
                        theme.danger_soft
                    })
                    .text_color(if success {
                        theme.accent_text()
                    } else {
                        theme.error_text()
                    })
                    .child(
                        Icon::new(if success {
                            IconName::CircleCheck
                        } else {
                            IconName::CircleAlert
                        })
                        .size(px(14.0))
                        .flex_shrink_0(),
                    )
                    .child(div().min_w_0().flex_1().child(text)),
                "ai-settings-feedback-enter",
                cx,
            )
        }))
        .into_any_element()
}

fn render_provider(
    form: &AiSettingsUi,
    app: &WeakEntity<KunTerminalApp>,
    theme: &KunTheme,
    cx: &App,
) -> AnyElement {
    let catalog = cx.global::<AiProviders>();
    let card = card(theme);
    let card = card.child(
        section_header(tr("AI 模型服务"), IconName::Bot, theme).child(
            div()
                .text_size(px(11.0))
                .text_color(theme.secondary_text())
                .max_w(px(210.0))
                .truncate()
                .child(if catalog.local_unavailable() {
                    catalog.label()
                } else {
                    format!("{} {}", tr("当前使用"), catalog.label())
                }),
        ),
    );
    let card = card.child(
        div().flex().items_center().gap(px(6.0)).children(
            [
                (tr("本地 CLI"), false, IconName::Terminal),
                (tr("API 提供商"), true, IconName::Cloud),
            ]
            .map(|(label, openai, icon)| {
                tab(
                    label,
                    label,
                    icon,
                    form.mode_openai == openai,
                    app,
                    theme,
                    move |app, _, cx| {
                        app.ai_settings.mode_openai = openai;
                        app.ai_settings.message = None;
                        if openai {
                            app.ai_settings.fetch_error = None;
                        }
                        cx.notify();
                    },
                )
                .disabled(catalog.saving)
            }),
        ),
    );
    card.child(if form.mode_openai {
        render_api_provider(form, app, theme, cx)
    } else {
        render_local_provider(form, app, theme, cx)
    })
    .into_any_element()
}

fn render_local_provider(
    form: &AiSettingsUi,
    app: &WeakEntity<KunTerminalApp>,
    theme: &KunTheme,
    cx: &App,
) -> AnyElement {
    let catalog = cx.global::<AiProviders>();
    let command = form.command.read(cx).value();
    let custom = !command.trim().is_empty() && !providers::is_preset(command.trim());
    let changed = form.mode_openai != catalog.using_openai()
        || catalog.current.local_command != command.trim();
    let local_model = catalog.current.local_model.trim().to_owned();
    let selected_local = catalog.selected_local();
    let effort = kun_core::ai::normalize_reasoning_effort(&catalog.current.reasoning_effort)
        .unwrap_or_default()
        .to_owned();

    let mut body = div().flex().flex_col().gap(px(10.0));
    body = body.child(field(
        tr("命令"),
        div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(
                div().min_w_0().flex_1().child(
                    Input::new(&form.command)
                        .disabled(catalog.saving)
                        .font_family("monospace")
                        .aria_label(tr("本地 CLI 命令")),
                ),
            )
            .when(custom, |row| {
                row.child(action_button(
                    compact_button("detect-cli", tr("检测 CLI"))
                        .h(px(32.0))
                        .icon(IconName::Search)
                        .loading(form.detecting_cli)
                        .disabled(catalog.scanning || catalog.saving),
                    app,
                    |app, window, cx| app.detect_local_cli(window, cx),
                ))
            }),
        theme,
    ));
    body = body.child(local_presets(command.trim(), catalog, app, theme));
    if let Some(option) = selected_local.cloned() {
        if !option.models.is_empty() {
            let option_command = option.command.to_owned();
            let mut model_section = div()
                .flex()
                .flex_col()
                .gap(px(5.0))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.secondary_text())
                        .child(tr("模型")),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(5.0))
                        .child(action_button(
                            toggle_button(
                                "local-model-default",
                                match option.default_model.as_deref() {
                                    Some(def) => format!(
                                        "{} · {}",
                                        tr("默认"),
                                        providers::local_model_display_name(&option, def)
                                    ),
                                    None => tr("默认").to_owned(),
                                },
                                local_model.is_empty(),
                                theme,
                            )
                            .disabled(catalog.saving),
                            app,
                            {
                                let command = option_command.clone();
                                move |app, window, cx| {
                                    app.select_provider(
                                        ProviderChoice::local_model(command.clone(), ""),
                                        window,
                                        cx,
                                    );
                                }
                            },
                        ))
                        .children(option.models.iter().map(|model| {
                            let selected = local_model == model.id;
                            let command = option_command.clone();
                            let id = model.id.clone();
                            action_button(
                                toggle_button(
                                    SharedString::from(format!("local-model-{}", model.id)),
                                    model.label.clone(),
                                    selected,
                                    theme,
                                )
                                .disabled(catalog.saving),
                                app,
                                move |app, window, cx| {
                                    app.select_provider(
                                        ProviderChoice::local_model(command.clone(), id.clone()),
                                        window,
                                        cx,
                                    );
                                },
                            )
                        })),
                );
            if let Some(current) = option.models.iter().find(|model| model.id == local_model) {
                model_section = model_section.child(
                    div()
                        .text_xs()
                        .text_color(theme.secondary_text())
                        .child(format!("{} · {}", tr("模型"), current.label)),
                );
            }
            body = body.child(model_section);
        } else {
            body = body.child(
                div()
                    .text_xs()
                    .text_color(theme.secondary_text())
                    .child(tr("该 CLI 使用默认模型")),
            );
        }
    } else if catalog.custom_command().is_some() {
        body = body.child(
            div()
                .text_xs()
                .text_color(theme.secondary_text())
                .child(tr("自定义命令使用其默认模型")),
        );
    }

    if catalog.supports_effort() {
        let mut levels: Vec<(String, &'static str)> = vec![(String::new(), tr("默认"))];
        for level in catalog.active_effort_levels() {
            let label = match level.as_str() {
                "low" => tr("低"),
                "medium" => tr("中"),
                "high" => tr("高"),
                "xhigh" => tr("极高"),
                "max" => tr("最大"),
                _ => continue,
            };
            levels.push((level, label));
        }
        body = body.child(
            div()
                .flex()
                .flex_col()
                .gap(px(5.0))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.secondary_text())
                        .child(tr("推理强度")),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(5.0))
                        .children(levels.into_iter().map(|(level, label)| {
                            let selected = effort == level;
                            action_button(
                                toggle_button(
                                    SharedString::from(format!("ai-effort-{level}")),
                                    label,
                                    selected,
                                    theme,
                                )
                                .disabled(catalog.saving),
                                app,
                                move |app, _, cx| app.set_reasoning_effort(&level, cx),
                            )
                        })),
                ),
        );
    } else if selected_local.is_some() {
        body = body.child(
            div()
                .text_xs()
                .text_color(theme.secondary_text())
                .child(tr("该 CLI 不支持推理强度")),
        );
    }

    body.child(
        div()
            .flex()
            .items_center()
            .justify_end()
            .gap(px(8.0))
            .pt(px(8.0))
            .border_t_1()
            .border_color(theme.line_soft)
            .when(changed, |el| {
                el.child(
                    div()
                        .text_xs()
                        .text_color(theme.warning_text())
                        .child(tr("未保存")),
                )
            })
            .child(action_button(
                controls::action_button("save-provider", tr("保存"))
                    .primary()
                    .icon(IconName::Save)
                    .loading(catalog.saving)
                    .disabled(!changed || catalog.saving),
                app,
                |app, window, cx| app.save_ai_provider(window, cx),
            )),
    )
    .into_any_element()
}

fn provider_changed(form: &AiSettingsUi, catalog: &AiProviders, cx: &App) -> bool {
    let name = form.provider_name.read(cx).value().trim().to_owned();
    let kind = form.provider_kind.trim().to_owned();
    let base_url = form.base_url.read(cx).value().trim().to_owned();
    let key = form.key.read(cx).value().trim().to_owned();
    let model = form.model.read(cx).value().trim().to_owned();
    let models = models_with_default(&form.provider_models, &model);
    let active_now = catalog.active_api_id().as_deref() == Some(form.provider_id.as_str());
    let Some(saved) = catalog.provider_by_id(&form.provider_id) else {
        return true;
    };
    saved.name != name
        || saved.kind != kind
        || saved.base_url != base_url
        || !key.is_empty()
        || saved.multi_modal != form.images
        || saved.models != models
        || form.provider_active != active_now
        || (active_now && catalog.current.openai_model.trim() != model)
}

fn render_api_provider(
    form: &AiSettingsUi,
    app: &WeakEntity<KunTerminalApp>,
    theme: &KunTheme,
    cx: &App,
) -> AnyElement {
    let catalog = cx.global::<AiProviders>();
    let active_id = catalog.active_api_id();
    let providers = catalog.api_providers();
    let selected_brand = Brand::from_kind(&form.provider_kind);
    let mode_changed = !catalog.using_openai() && form.provider_active;
    let changed = provider_changed(form, catalog, cx) || mode_changed;
    let provider_is_saved = catalog
        .current
        .providers
        .iter()
        .any(|item| item.id == form.provider_id);

    let mut list = div()
        .flex()
        .flex_col()
        .gap(px(5.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.secondary_text())
                        .child(tr("API 提供商")),
                )
                .child(action_button(
                    compact_button("ai-add-provider", tr("新增提供商"))
                        .ghost()
                        .icon(IconName::Plus)
                        .disabled(catalog.saving),
                    app,
                    |app, window, cx| app.new_provider_draft(window, cx),
                )),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .children(providers.into_iter().map(|provider| {
                    let id = provider.id.clone();
                    let selected = form.provider_id == id;
                    let active = active_id.as_deref() == Some(id.as_str());
                    let brand = Brand::from_api_provider(
                        &provider.kind,
                        &provider.name,
                        &provider.base_url,
                        &provider.models,
                    );
                    let title = if provider.name.trim().is_empty() {
                        tr(brand.label()).to_owned()
                    } else {
                        provider.name.clone()
                    };
                    let subtitle = if provider.base_url.trim().is_empty() {
                        tr("默认服务地址").to_owned()
                    } else {
                        provider.base_url.clone()
                    };
                    let row = Button::new(
                        NativeButton::new(SharedString::from(format!("ai-provider-row-{id}")))
                            .xsmall()
                            .w_full()
                            .h(px(44.0))
                            .px(px(8.0))
                            .rounded(px(6.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .accessibility_label(title.clone()),
                    )
                    .outline()
                    .selected(selected)
                    .when(selected, |el| {
                        el.bg(theme.primary_soft).text_color(theme.accent_text())
                    })
                    .disabled(catalog.saving)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(9.0))
                            .w_full()
                            .min_w_0()
                            .child(controls::brand_icon(brand, px(18.0), theme))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .truncate()
                                            .child(title),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.0))
                                            .text_color(theme.secondary_text())
                                            .truncate()
                                            .child(subtitle),
                                    ),
                            )
                            .when(active, |el| {
                                el.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(3.0))
                                        .flex_shrink_0()
                                        .text_size(px(10.0))
                                        .text_color(theme.accent_text())
                                        .child(Icon::new(IconName::Check).size(px(12.0)))
                                        .child(tr("当前使用")),
                                )
                            }),
                    );
                    action_button(row, app, move |app, window, cx| {
                        app.edit_provider(id.clone(), window, cx)
                    })
                })),
        );
    list = list.child(div().h(px(1.0)).flex_shrink_0().bg(theme.line_soft));

    let mut editor = div()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.secondary_text())
                .child(tr("提供商设置")),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(5.0))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.secondary_text())
                        .child(tr("提供商类型")),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(5.0))
                        .children(Brand::PRESETS.map(|brand| {
                            let selected = selected_brand == brand;
                            action_button(
                                toggle_button(
                                    SharedString::from(format!(
                                        "provider-preset-{}",
                                        brand_defaults(brand).0
                                    )),
                                    tr(brand.label()),
                                    selected,
                                    theme,
                                )
                                .icon(brand)
                                .disabled(catalog.saving),
                                app,
                                move |app, window, cx| app.apply_provider_preset(brand, window, cx),
                            )
                        })),
                ),
        )
        .child(field(
            tr("名称"),
            Input::new(&form.provider_name)
                .disabled(catalog.saving)
                .aria_label(tr("提供商名称")),
            theme,
        ))
        .child(field(
            tr("服务地址"),
            Input::new(&form.base_url)
                .disabled(catalog.saving)
                .aria_label(tr("服务地址")),
            theme,
        ))
        .child(field(
            tr("API 密钥"),
            Input::new(&form.key)
                .disabled(catalog.saving)
                .content_type(InputContentType::Password)
                .mask_toggle()
                .aria_label(tr("API 密钥")),
            theme,
        ))
        .child(field(
            tr("默认模型"),
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    div().min_w_0().flex_1().child(
                        Input::new(&form.model)
                            .disabled(catalog.saving)
                            .aria_label(tr("默认模型")),
                    ),
                )
                .child(action_button(
                    compact_button("fetch-models", tr("拉取模型"))
                        .h(px(32.0))
                        .icon(IconName::RefreshCw)
                        .loading(form.fetching_models)
                        .disabled(catalog.saving || form.fetching_models),
                    app,
                    |app, window, cx| app.fetch_models_for_form(window, cx),
                )),
            theme,
        ));
    if form.provider_models.is_empty() {
        editor = editor.child(
            div()
                .text_xs()
                .text_color(theme.secondary_text())
                .child(tr("点击“拉取模型”获取可用模型，或手动输入模型名称")),
        );
    } else {
        let current_model = form.model.read(cx).value().trim().to_owned();
        editor = editor.child(
            div()
                .id("provider-model-list")
                .max_h(px(132.0))
                .overflow_y_scroll()
                .flex()
                .flex_wrap()
                .gap(px(5.0))
                .children(form.provider_models.iter().map(|model| {
                    let selected = current_model == model.trim();
                    let value = model.clone();
                    action_button(
                        toggle_button(
                            SharedString::from(format!("provider-model-{model}")),
                            model.clone(),
                            selected,
                            theme,
                        )
                        .disabled(catalog.saving),
                        app,
                        move |app, window, cx| {
                            app.ai_settings
                                .model
                                .update(cx, |input, cx| input.set_value(value.clone(), window, cx));
                            cx.notify();
                        },
                    )
                })),
        );
    }
    if let Some(error) = &form.fetch_error {
        editor = editor.child(
            div()
                .text_xs()
                .text_color(theme.error_text())
                .child(crate::i18n::error(error)),
        );
    }
    editor = editor.child(
        div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap(px(6.0))
            .child(action_button(
                toggle_button("provider-images", tr("图片输入"), form.images, theme)
                    .icon(IconName::Image)
                    .disabled(catalog.saving),
                app,
                |app, _, cx| {
                    app.ai_settings.images = !app.ai_settings.images;
                    cx.notify();
                },
            ))
            .child(action_button(
                toggle_button(
                    "provider-active",
                    tr("设为当前"),
                    form.provider_active,
                    theme,
                )
                .disabled(catalog.saving),
                app,
                |app, _, cx| {
                    app.ai_settings.provider_active = true;
                    cx.notify();
                },
            )),
    );
    editor = editor.child(
        div()
            .flex()
            .items_center()
            .justify_end()
            .gap(px(8.0))
            .pt(px(8.0))
            .border_t_1()
            .border_color(theme.line_soft)
            .when(changed, |el| {
                el.child(
                    div()
                        .text_xs()
                        .text_color(theme.warning_text())
                        .child(tr("未保存")),
                )
            })
            .when(provider_is_saved, |el| {
                el.child(action_button(
                    icon_button("delete-provider", IconName::Trash, tr("删除提供商"))
                        .w(px(32.0))
                        .h(px(32.0))
                        .tint(theme.danger_soft, theme.error_text())
                        .text_color(theme.error_text())
                        .disabled(catalog.saving),
                    app,
                    |app, window, cx| app.confirm_delete_provider(window, cx),
                ))
            })
            .child(action_button(
                controls::action_button("save-provider", tr("保存提供商"))
                    .primary()
                    .icon(IconName::Save)
                    .loading(catalog.saving)
                    .disabled(!changed || catalog.saving),
                app,
                |app, window, cx| app.save_ai_provider(window, cx),
            )),
    );

    div()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(list)
        .child(editor)
        .into_any_element()
}

fn local_presets(
    command: &str,
    catalog: &AiProviders,
    app: &WeakEntity<KunTerminalApp>,
    theme: &KunTheme,
) -> impl IntoElement {
    let preferred = preferred_local_cli(command, &catalog.local);
    let fallback = preferred.filter(|item| !command.is_empty() && command != item.command);
    div()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.secondary_text())
                        .child(tr("快速预设")),
                )
                .child(action_button(
                    compact_button("rescan-local-cli", tr("重新检测"))
                        .ghost()
                        .icon(IconName::RefreshCw)
                        .loading(catalog.scanning)
                        .disabled(catalog.saving),
                    app,
                    |app, _, cx| {
                        app.ai_settings.message = None;
                        AiProviders::refresh(cx);
                    },
                )),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(6.0))
                .children(LOCAL_CLI_PRESETS.iter().map(|&(label, command)| {
                    let path = catalog
                        .local
                        .iter()
                        .find(|option| option.command == command)
                        .and_then(|option| option.path.as_ref());
                    let selected = preferred.is_some_and(|item| item.command == command);
                    let status = if catalog.scanning {
                        tr("检测中")
                    } else if path.is_some() {
                        tr("已检测")
                    } else if catalog.scan_error.is_some() {
                        tr("检测失败")
                    } else {
                        tr("未安装")
                    };
                    let tooltip = path
                        .map(|path| path.display().to_string())
                        .unwrap_or_else(|| command.to_owned());
                    action_button(
                        toggle_button(
                            SharedString::from(format!("cli-preset-{label}")),
                            format!("{label}  ·  {status}"),
                            selected,
                            theme,
                        )
                        .icon(Brand::from_command(command))
                        .tooltip(tooltip)
                        .toggled(selected)
                        .disabled(catalog.scanning || catalog.saving || path.is_none()),
                        app,
                        move |app, window, cx| {
                            app.select_provider(ProviderChoice::local(command), window, cx);
                        },
                    )
                })),
        )
        .when_some(catalog.scan_error.clone(), |el, error| {
            el.child(
                div()
                    .text_xs()
                    .text_color(theme.error_text())
                    .child(crate::i18n::error(&error)),
            )
        })
        .when_some(fallback, |el, item| {
            el.child(
                div()
                    .text_xs()
                    .text_color(theme.warning_text())
                    .child(format!("{} {}", tr("原预设不可用，自动使用"), item.label)),
            )
        })
}

fn render_assets(
    form: &AiSettingsUi,
    info: &ConfigLoadResult,
    app: &WeakEntity<KunTerminalApp>,
    theme: &KunTheme,
    cx: &App,
) -> AnyElement {
    let records = form.asset.records(info);
    let kind = form.asset;
    let can_save = !form.name.read(cx).value().trim().is_empty()
        && !form.text.read(cx).value().trim().is_empty();
    card(theme)
        .child(
            section_header(form.asset.label(), IconName::Layers, theme).child(action_button(
                compact_button("ai-add-asset", tr("新建")).icon(IconName::Plus),
                app,
                move |app, window, cx| {
                    app.select_asset(kind, None, window, cx);
                    cx.focus_view(&app.ai_settings.name, window);
                },
            )),
        )
        .when(records.is_empty(), |el| {
            el.child(
                div()
                    .text_xs()
                    .text_color(theme.secondary_text())
                    .child(tr("暂无条目")),
            )
        })
        .children(records.iter().map(|item| {
            let record = item.clone();
            let label = item[form.asset.title()]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            let id = item[form.asset.key()].as_str().unwrap_or_default();
            let selected = form.entry_id.as_deref() == Some(id) && form.editing_asset;
            action_button(
                list_button(
                    SharedString::from(format!("ai-entry-{id}")),
                    label,
                    Some(IconName::FileText),
                )
                .w_full()
                .selected(selected)
                .when(selected, |el| {
                    el.bg(theme.primary_soft).text_color(theme.accent_text())
                }),
                app,
                move |app, window, cx| app.select_asset(kind, Some(record.clone()), window, cx),
            )
        }))
        .when(form.editing_asset, |el| {
            el.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .p(px(10.0))
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(theme.line_soft)
                    .bg(theme.canvas)
                    .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).child(
                        if form.entry_id.is_some() {
                            tr("编辑条目")
                        } else {
                            tr("新建条目")
                        },
                    ))
                    .child(field(
                        if kind == Asset::Memory {
                            tr("连接名称或 ID")
                        } else {
                            tr("名称")
                        },
                        Input::new(&form.name).aria_label(if kind == Asset::Memory {
                            tr("连接名称或 ID")
                        } else {
                            tr("名称")
                        }),
                        theme,
                    ))
                    .child(field(
                        tr("内容"),
                        Editor::new(&form.text).h(px(124.0)),
                        theme,
                    ))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap(px(8.0))
                            .when(form.entry_id.is_some(), |el| {
                                el.child(action_button(
                                    icon_button("delete-asset", IconName::Trash, tr("删除条目"))
                                        .w(px(32.0))
                                        .h(px(32.0))
                                        .tint(theme.danger_soft, theme.error_text())
                                        .text_color(theme.error_text()),
                                    app,
                                    |app, window, cx| app.confirm_delete_ai_asset(window, cx),
                                ))
                            })
                            .child(action_button(
                                controls::action_button("cancel-asset", tr("取消")),
                                app,
                                |app, _, cx| {
                                    app.ai_settings.editing_asset = false;
                                    app.ai_settings.entry_id = None;
                                    app.ai_settings.message = None;
                                    cx.notify();
                                },
                            ))
                            .child(action_button(
                                controls::action_button("save-asset", tr("保存条目"))
                                    .primary()
                                    .disabled(!can_save),
                                app,
                                |app, window, cx| app.save_asset(false, window, cx),
                            )),
                    ),
            )
        })
        .into_any_element()
}

fn card(theme: &KunTheme) -> gpui_kit::Div {
    div()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .p(px(14.0))
        .bg(theme.surface)
        .border_1()
        .border_color(theme.line)
        .rounded(px(7.0))
}

fn section_header(title: &'static str, icon: IconName, theme: &KunTheme) -> gpui_kit::Div {
    div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .child(icon_tile(theme, icon))
        .child(
            div()
                .flex_1()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        )
}

fn field(label: &'static str, input: impl IntoElement, theme: &KunTheme) -> impl IntoElement {
    div()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.secondary_text())
                .child(label),
        )
        .child(input)
}

fn tab(
    id: &'static str,
    label: &'static str,
    icon: impl Into<crate::views::controls::UiIcon>,
    selected: bool,
    app: &WeakEntity<KunTerminalApp>,
    theme: &KunTheme,
    act: impl Fn(&mut KunTerminalApp, &mut Window, &mut Context<KunTerminalApp>) + 'static,
) -> Button {
    action_button(
        toggle_button(id, label, selected, theme).icon(icon),
        app,
        act,
    )
}

fn action_button(
    button: Button,
    app: &WeakEntity<KunTerminalApp>,
    act: impl Fn(&mut KunTerminalApp, &mut Window, &mut Context<KunTerminalApp>) + 'static,
) -> Button {
    let app = app.clone();
    button.on_click(move |_, window, cx| {
        let _ = app.update(cx, |app, cx| act(app, window, cx));
    })
}
