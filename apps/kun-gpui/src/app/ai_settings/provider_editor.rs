//! Window-local provider drafts. Only an explicit save changes the shared catalog.
mod dialog;

use super::*;
use gpui_kit::FocusHandle;
use gpui_kit::component::select::{SearchableVec, SelectEvent, SelectState};
use gpui_kit::component::slider::{SliderEvent, SliderState};
use kun_core::ai::{provider_requires_api_key, start_provider_models, validate_api_provider};
use kun_core::config::same_api_endpoint;
use std::time::Instant;

pub(super) const WINDOW_STOPS: [(u64, &str); 7] = [
    (64_000, "64K"),
    (128_000, "128K"),
    (200_000, "200K"),
    (256_000, "256K"),
    (400_000, "400K"),
    (512_000, "512K"),
    (1_000_000, "1M"),
];

pub(super) fn window_stop_index(tokens: u64) -> f32 {
    if tokens <= WINDOW_STOPS[0].0 {
        return 0.0;
    }
    let last = WINDOW_STOPS.len() - 1;
    if tokens >= WINDOW_STOPS[last].0 {
        return last as f32;
    }
    let target = (tokens as f64).ln();
    WINDOW_STOPS
        .iter()
        .enumerate()
        .min_by(|(_, (a, _)), (_, (b, _))| {
            ((*a as f64).ln() - target)
                .abs()
                .total_cmp(&((*b as f64).ln() - target).abs())
        })
        .map(|(i, _)| i as f32)
        .unwrap_or(0.0)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ProbeKind {
    Test,
    Fetch,
}

struct Probe {
    id: Uuid,
    kind: ProbeKind,
    task: tokio::task::AbortHandle,
}

impl Drop for Probe {
    fn drop(&mut self) {
        self.task.abort();
    }
}

struct HeaderInput {
    name: Entity<InputState>,
    value: Entity<InputState>,
    saved: bool,
}

pub(super) struct ProviderDraft {
    original: Option<AiApiProvider>,
    revision: u64,
    id: String,
    kind: String,
    name: Entity<InputState>,
    base_url: Entity<InputState>,
    last_address: String,
    key: Entity<InputState>,
    model: Entity<InputState>,
    window_tokens: Entity<InputState>,
    window_slider: Entity<SliderState>,
    window_model: String,
    original_window: Option<u64>,
    timeout: Entity<InputState>,
    headers: Vec<HeaderInput>,
    models: Vec<String>,
    select: Entity<SelectState<SearchableVec<String>>>,
    manual: bool,
    images: bool,
    active: bool,
    advanced: bool,
    focus: FocusHandle,
    previous_focus: Option<FocusHandle>,
    pub(super) feedback: Option<AiFeedback>,
    request: Option<Probe>,
    pub(super) saving: bool,
}

#[derive(Clone, Copy)]
enum Field {
    Display,
    Model,
    Window,
    Endpoint,
    Request,
    Secret,
}

fn input(
    value: String,
    placeholder: &'static str,
    field: Field,
    window: &mut Window,
    cx: &mut Context<KunTerminalApp>,
) -> Entity<InputState> {
    let input = cx.new(|cx| {
        InputState::new(window, cx)
            .masked(matches!(field, Field::Secret))
            .default_value(value)
    });
    crate::i18n::placeholder(&input, placeholder, window, cx);
    cx.subscribe_in(&input, window, move |app, _, event, window, cx| {
        if matches!(event, InputEvent::Change)
            && let Some(draft) = app.ai_settings.provider.as_mut()
        {
            match field {
                Field::Display => (),
                Field::Model => draft.sync_model_window(window, cx),
                Field::Window => draft.sync_window_slider(window, cx),
                Field::Endpoint => {
                    let url = draft.base_url.read(cx).value();
                    if draft.last_address != url.trim().trim_end_matches('/') {
                        draft.reset_endpoint(window, cx);
                    }
                }
                Field::Request | Field::Secret => draft.invalidate_request(),
            }
            draft.feedback = None;
            cx.notify();
        }
    })
    .detach();
    input
}

impl HeaderInput {
    fn new(
        name: String,
        saved: bool,
        window: &mut Window,
        cx: &mut Context<KunTerminalApp>,
    ) -> Self {
        Self {
            name: input(name, "请求头名称", Field::Request, window, cx),
            value: input(
                String::new(),
                if saved {
                    "留空保留原值"
                } else {
                    "请求头值"
                },
                Field::Secret,
                window,
                cx,
            ),
            saved,
        }
    }
}

impl ProviderDraft {
    fn new(
        mut entry: AiApiProvider,
        original: Option<AiApiProvider>,
        active: bool,
        window: &mut Window,
        cx: &mut Context<KunTerminalApp>,
    ) -> Self {
        let editing = original.is_some();
        if entry.base_url.trim().is_empty() {
            entry.base_url = "https://api.openai.com".into();
        }
        let model = entry.models.first().cloned().unwrap_or_default();
        let ctx_settings = context_settings(cx);
        let original_window = ctx_settings.model_window(&model);
        let fallback = crate::terminal_workspace::ai::fallback_window_for_model(&model, &ctx_settings);
        let window_slider = cx.new(|_| {
            SliderState::new()
                .min(0.0)
                .max((WINDOW_STOPS.len() - 1) as f32)
                .step(1.0)
                .default_value(window_stop_index(original_window.unwrap_or(fallback)))
        });
        cx.subscribe_in(&window_slider, window, |app, _, event: &SliderEvent, window, cx| {
            let value = match event {
                SliderEvent::Change(val) | SliderEvent::Release(val) => val,
            };
            let idx = (value.end().round().max(0.0) as usize).min(WINDOW_STOPS.len() - 1);
            let tokens = WINDOW_STOPS[idx].0;
            if let Some(draft) = app.ai_settings.provider.as_mut() {
                draft.window_tokens.update(cx, |input, cx| {
                    input.set_value(tokens.to_string(), window, cx)
                });
                draft.feedback = None;
                cx.notify();
            }
        })
        .detach();
        let items = SearchableVec::new(entry.models.clone());
        let select = cx.new(|cx| {
            let mut state = SelectState::new(items, None, window, cx).searchable(true);
            state.set_selected_value(&model, window, cx);
            state
        });
        cx.subscribe_in(
            &select,
            window,
            |app, _, event: &SelectEvent<SearchableVec<String>>, window, cx| {
                if let SelectEvent::Confirm(Some(value)) = event
                    && let Some(draft) = app.ai_settings.provider.as_mut()
                {
                    draft
                        .model
                        .update(cx, |input, cx| input.set_value(value.clone(), window, cx));
                    // set_value does not emit InputEvent::Change.
                    draft.sync_model_window(window, cx);
                    cx.notify();
                }
            },
        )
        .detach();
        let timeout = if entry.timeout_seconds == 0 {
            String::new()
        } else {
            entry.timeout_seconds.to_string()
        };
        let headers = entry
            .custom_headers
            .keys()
            .map(|name| HeaderInput::new(name.clone(), editing, window, cx))
            .collect();
        Self {
            original,
            revision: cx.global::<AiProviders>().revision(&entry.id),
            id: entry.id,
            kind: entry.kind,
            name: input(entry.name, "提供商名称", Field::Display, window, cx),
            last_address: entry.base_url.trim().trim_end_matches('/').to_owned(),
            base_url: input(
                entry.base_url,
                "https://api.example.com/v1",
                Field::Endpoint,
                window,
                cx,
            ),
            key: Self::key_input(editing && entry.has_api_key, window, cx),
            timeout: input(timeout, "留空使用默认超时", Field::Request, window, cx),
            window_tokens: input(
                original_window.map(|n| n.to_string()).unwrap_or_default(),
                "默认",
                Field::Window,
                window,
                cx,
            ),
            window_slider,
            window_model: model.trim().to_lowercase(),
            original_window,
            model: input(model, "输入模型名称", Field::Model, window, cx),
            headers,
            manual: entry.models.is_empty(),
            models: entry.models,
            select,
            images: entry.multi_modal,
            active,
            advanced: false,
            focus: cx.focus_handle(),
            previous_focus: window.focused(cx),
            feedback: None,
            request: None,
            saving: false,
        }
    }

    fn key_input(
        saved: bool,
        window: &mut Window,
        cx: &mut Context<KunTerminalApp>,
    ) -> Entity<InputState> {
        let placeholder = if saved {
            "API 密钥（留空保留已保存的密钥）"
        } else {
            "请输入 API 密钥"
        };
        input(String::new(), placeholder, Field::Secret, window, cx)
    }

    fn invalidate_request(&mut self) {
        self.request = None;
        self.feedback = None;
    }

    pub(super) fn fallback_window(&self, cx: &App) -> u64 {
        crate::terminal_workspace::ai::fallback_window_for_model(
            &self.model.read(cx).value(),
            &context_settings(cx),
        )
    }

    pub(super) fn sync_window_slider(
        &mut self,
        window: &mut Window,
        cx: &mut Context<KunTerminalApp>,
    ) {
        let raw = self.window_tokens.read(cx).value().to_string();
        let target = if raw.trim().is_empty() {
            self.fallback_window(cx)
        } else if let Ok(n) = context::parse_window(&raw) {
            n
        } else {
            return;
        };
        let index = window_stop_index(target);
        self.window_slider
            .update(cx, |slider, cx| slider.set_value(index, window, cx));
    }

    pub(super) fn set_window_tokens(
        &mut self,
        tokens: Option<u64>,
        window: &mut Window,
        cx: &mut Context<KunTerminalApp>,
    ) {
        let text = tokens.map(|n| n.to_string()).unwrap_or_default();
        self.window_tokens
            .update(cx, |input, cx| input.set_value(text, window, cx));
        self.sync_window_slider(window, cx);
        self.feedback = None;
        cx.notify();
    }

    pub(super) fn sync_model_window(
        &mut self,
        window: &mut Window,
        cx: &mut Context<KunTerminalApp>,
    ) {
        let model = self.model.read(cx).value().trim().to_lowercase();
        let saved = context_settings(cx).model_window(&model);
        if model == self.window_model {
            let old = self
                .original_window
                .map(|n| n.to_string())
                .unwrap_or_default();
            if saved == self.original_window || self.window_tokens.read(cx).value().trim() != old {
                self.sync_window_slider(window, cx);
                return;
            }
        }
        self.window_model = model;
        self.original_window = saved;
        let text = saved.map(|n| n.to_string()).unwrap_or_default();
        self.window_tokens
            .update(cx, |input, cx| input.set_value(text, window, cx));
        self.sync_window_slider(window, cx);
    }

    fn window_edit(&self, cx: &App) -> Result<Option<(String, Option<u64>)>, String> {
        let model = self.model.read(cx).value().trim().to_lowercase();
        let text = self.window_tokens.read(cx).value();
        let tokens = if text.trim().is_empty() {
            None
        } else {
            Some(context::parse_window(&text)?)
        };
        if tokens == self.original_window {
            return Ok(None);
        }
        if model != self.window_model
            || context_settings(cx).model_window(&model) != self.original_window
        {
            return Err(tr("模型窗口已更改，请重新打开编辑器。").to_owned());
        }
        Ok(Some((model, tokens)))
    }

    fn stale(&self, cx: &App) -> bool {
        let catalog = cx.global::<AiProviders>();
        self.original.is_some()
            && (catalog.revision(&self.id) != self.revision
                || catalog.provider_by_id(&self.id).is_none())
    }

    pub(super) fn check_revision(&mut self, cx: &App) {
        if !self.saving && self.stale(cx) {
            self.invalidate_request();
        }
    }

    fn endpoint(&self, cx: &App) -> AiApiProvider {
        AiApiProvider {
            id: self.id.clone(),
            kind: self.kind.clone(),
            base_url: self.base_url.read(cx).value().trim().into(),
            ..Default::default()
        }
    }

    fn can_keep_key(&self, cx: &App) -> bool {
        self.original
            .as_ref()
            .is_some_and(|old| old.has_api_key && same_api_endpoint(old, &self.endpoint(cx)))
    }

    fn is_current(&self, cx: &App) -> bool {
        let catalog = cx.global::<AiProviders>();
        catalog.using_openai() && catalog.active_api_id().as_deref() == Some(self.id.as_str())
    }

    fn reset_endpoint(&mut self, window: &mut Window, cx: &mut Context<KunTerminalApp>) {
        self.invalidate_request();
        self.last_address = self
            .base_url
            .read(cx)
            .value()
            .trim()
            .trim_end_matches('/')
            .to_owned();
        // Replace secret inputs entirely so undo cannot recover credentials
        // typed for a different service. Never send an old model list either.
        self.key = Self::key_input(self.can_keep_key(cx), window, cx);
        self.headers.clear();
        self.models.clear();
        self.manual = true;
        self.images = false;
        self.model
            .update(cx, |field, cx| field.set_value("", window, cx));
        self.sync_model_window(window, cx);
        self.select.update(cx, |state, cx| {
            state.set_items(SearchableVec::new(Vec::new()), window, cx)
        });
    }

    fn entry(&self, cx: &App, saving: bool) -> Result<AiApiProvider, String> {
        if self.stale(cx) {
            return Err("提供商配置已变化，请重新打开。".into());
        }
        let mut entry = self.endpoint(cx);
        entry.name = self.name.read(cx).value().trim().to_string();
        if entry.name.is_empty() {
            entry.name = tr(Brand::from_kind(&self.kind).label()).into();
        }
        entry.api_key = self.key.read(cx).value().trim().into();
        entry.multi_modal = self.images;
        entry.has_api_key = self.can_keep_key(cx);
        let timeout = self.timeout.read(cx).value();
        if !timeout.trim().is_empty() {
            entry.timeout_seconds = timeout
                .trim()
                .parse::<u64>()
                .ok()
                .filter(|n| (1..=600).contains(n))
                .ok_or("请求超时须为 1–600 秒，留空使用默认值。")?;
        }
        for header in &self.headers {
            let name = header.name.read(cx).value().trim().to_owned();
            let value = header.value.read(cx).value().trim().to_owned();
            if name.is_empty() && value.is_empty() && !header.saved {
                continue;
            }
            if value.is_empty()
                && !(header.saved
                    && self.original.as_ref().is_some_and(|old| {
                        same_api_endpoint(old, &entry)
                            && old
                                .custom_headers
                                .keys()
                                .any(|key| key.eq_ignore_ascii_case(&name))
                    }))
            {
                return Err("请填写自定义请求头的值。".into());
            }
            if entry.custom_headers.insert(name, value).is_some() {
                return Err("自定义请求头名称无效或重复。".into());
            }
        }
        validate_api_provider(&entry).map_err(|e| e.to_string())?;
        if entry.api_key.is_empty()
            && !entry.has_api_key
            && provider_requires_api_key(&entry.base_url)
        {
            return Err("请输入 API 密钥".into());
        }
        let model = self.model.read(cx).value();
        if saving && (model.trim().is_empty() || model.contains([',', '\n', '\r'])) {
            return Err("请选择或输入一个默认模型。".into());
        }
        if saving {
            entry.models = models_with_default(&self.models, &model);
        }
        Ok(entry)
    }

    fn validation_error(&self, cx: &App) -> Option<String> {
        self.entry(cx, true)
            .and_then(|_| self.window_edit(cx))
            .err()
            .map(|error| crate::i18n::error(&error))
    }

    fn finish_request(
        &mut self,
        id: Uuid,
        result: Result<Vec<String>, String>,
        elapsed_ms: u128,
        window: &mut Window,
        cx: &mut Context<KunTerminalApp>,
    ) {
        // Even an aborted task may have a completed response queued on the UI thread.
        let Some(request) = &self.request else { return };
        if request.id != id || self.stale(cx) {
            return;
        }
        let kind = request.kind;
        self.request = None;
        self.feedback = Some(match result {
            Ok(models) if kind == ProbeKind::Test => AiFeedback::Tested(
                self.name.read(cx).value().to_string(),
                models.len(),
                elapsed_ms,
            ),
            Ok(models) => {
                let count = models.len();
                self.set_models(models, window, cx);
                AiFeedback::Fetched(count)
            }
            Err(message) => AiFeedback::Error(message),
        });
        cx.notify();
    }

    fn set_models(
        &mut self,
        models: Vec<String>,
        window: &mut Window,
        cx: &mut Context<KunTerminalApp>,
    ) {
        let mut current = self.model.read(cx).value().trim().to_owned();
        if current.is_empty()
            && let Some(first) = models.first()
        {
            current = first.clone();
            self.model
                .update(cx, |input, cx| input.set_value(current.clone(), window, cx));
            self.sync_model_window(window, cx);
        }
        self.models = models_with_default(&models, &current);
        self.manual = self.models.is_empty();
        self.select.update(cx, |state, cx| {
            state.set_items(SearchableVec::new(self.models.clone()), window, cx);
            state.set_selected_value(&current, window, cx);
        });
    }
}

// Materialize the legacy, single-provider row before adding a second account.
fn editable_catalog(catalog: &AiProviders) -> AIProviderSettings {
    let mut next = catalog.current.clone();
    if next.providers.is_empty() && catalog.has_configured_api() {
        next.providers = catalog.api_providers();
        next.active_provider_id = providers::DEFAULT_PROVIDER_ID.to_owned();
    }
    next
}

fn set_active(next: &mut AIProviderSettings, entry: &AiApiProvider) {
    next.active_provider_id = entry.id.clone();
    next.openai_base_url = entry.base_url.clone();
    next.openai_model = entry.models.first().cloned().unwrap_or_default();
    next.openai_models = entry.models.clone();
    next.openai_multi_modal = entry.multi_modal;
}

fn save_entry(
    catalog: &AiProviders,
    original: Option<&AiApiProvider>,
    entry: AiApiProvider,
    activate: bool,
) -> Result<AIProviderSettings, String> {
    let mut next = editable_catalog(catalog);
    let existing = next.providers.iter().position(|p| p.id == entry.id);
    if existing.map(|i| &next.providers[i]) != original {
        return Err("提供商配置已变化，请重新打开。".into());
    }
    if activate {
        next.mode = "openai".into();
    }
    if activate || next.active_provider_id == entry.id || next.providers.is_empty() {
        let keep_chat_model = next.active_provider_id == entry.id
            && original.is_some_and(|old| {
                old.models.first() == entry.models.first() && same_api_endpoint(old, &entry)
            })
            && entry.models.contains(&next.openai_model);
        set_active(&mut next, &entry);
        if keep_chat_model {
            next.openai_model.clone_from(&catalog.current.openai_model);
        }
    }
    if let Some(index) = existing {
        next.providers[index] = entry;
    } else {
        next.providers.push(entry);
    }
    Ok(next)
}

fn remove_entry(catalog: &AiProviders, id: &str) -> Option<AIProviderSettings> {
    let mut next = editable_catalog(catalog);
    let index = next.providers.iter().position(|p| p.id == id)?;
    next.providers.remove(index);
    if next.providers.is_empty() {
        next.active_provider_id.clear();
        next.openai_base_url.clear();
        next.openai_model.clear();
        next.openai_models.clear();
        next.openai_multi_modal = false;
        next.openai_api_key.clear();
        next.has_openai_api_key = false;
        next.mode = "local".into();
    } else if id == next.active_provider_id {
        let first = next.providers[0].clone();
        set_active(&mut next, &first);
    }
    Some(next)
}

// Recover only the specific secrets needed for this one request, never for
// rendering or duplication. A saved ID alone does not authorize a new host.
fn resolve_request(
    store: &kun_core::ConfigStore,
    mut entry: AiApiProvider,
) -> Result<AiApiProvider, String> {
    if entry.has_api_key && entry.api_key.is_empty()
        || entry.custom_headers.values().any(String::is_empty)
    {
        let stored = store
            .load_api_provider_by_id(&entry.id)
            .map_err(|e| e.to_string())?
            .filter(|old| same_api_endpoint(old, &entry))
            .ok_or("提供商配置已变化，请重新打开。")?;
        if entry.api_key.is_empty() && entry.has_api_key {
            entry.api_key = stored.api_key;
        }
        for (key, value) in &mut entry.custom_headers {
            if value.is_empty() {
                *value = stored
                    .custom_headers
                    .iter()
                    .find(|(name, _)| name.eq_ignore_ascii_case(key))
                    .map(|(_, value)| value.clone())
                    .ok_or("请填写自定义请求头的值。")?;
            }
        }
    }
    Ok(entry)
}

impl KunTerminalApp {
    fn open_provider_dialog(
        &mut self,
        mut entry: AiApiProvider,
        editing: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let catalog = cx.global::<AiProviders>();
        if self.ai_settings.provider.is_some() || catalog.saving {
            return;
        }
        let active = if editing {
            catalog.using_openai() && catalog.active_api_id().as_deref() == Some(entry.id.as_str())
        } else {
            !catalog.has_configured_api()
        };
        // The persisted snapshot is used solely to check for stale edits.
        let original = editing.then(|| entry.clone());
        if active && editing {
            // Changing the model in a chat must not silently change the
            // provider's default when editing unrelated settings.
            merge_model(&mut entry.models, &catalog.current.openai_model);
        }
        let draft = ProviderDraft::new(entry, original, active, window, cx);
        cx.focus_view(&draft.name, window);
        self.ai_settings.message = None;
        self.ai_settings.provider = Some(draft);
        cx.notify();
    }

    pub(super) fn new_provider_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (kind, name, base) = brand_defaults(Brand::OpenAi);
        self.open_provider_dialog(
            AiApiProvider {
                id: Uuid::new_v4().to_string(),
                kind: kind.into(),
                name: name.into(),
                base_url: base.into(),
                ..Default::default()
            },
            false,
            window,
            cx,
        );
    }

    pub(super) fn edit_provider(
        &mut self,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(entry) = cx.global::<AiProviders>().provider_by_id(&id) {
            self.open_provider_dialog(entry, true, window, cx);
        }
    }

    pub(super) fn duplicate_provider(
        &mut self,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(mut entry) = cx.global::<AiProviders>().provider_by_id(&id) else {
            return;
        };
        entry.id = Uuid::new_v4().to_string();
        entry.name.push_str(if crate::i18n::english() {
            " (copy)"
        } else {
            "（副本）"
        });
        entry.api_key.clear();
        entry.has_api_key = false;
        entry.custom_headers.clear();
        self.open_provider_dialog(entry, false, window, cx);
    }

    pub(super) fn dismiss_provider_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .ai_settings
            .provider
            .as_ref()
            .is_some_and(|draft| draft.saving)
        {
            return;
        }
        if let Some(draft) = self.ai_settings.provider.take() {
            window.focus(
                draft.previous_focus.as_ref().unwrap_or(&self.root_focus),
                cx,
            );
            cx.notify();
        }
    }

    fn apply_provider_preset(&mut self, brand: Brand, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = &mut self.ai_settings.provider else {
            return;
        };
        let (kind, name, base) = brand_defaults(brand);
        if draft.saving || draft.kind == kind {
            return;
        }
        draft.kind = kind.into();
        if draft.name.read(cx).value().trim().is_empty()
            || is_preset_name(&draft.name.read(cx).value())
        {
            draft
                .name
                .update(cx, |input, cx| input.set_value(tr(name), window, cx));
        }
        draft
            .base_url
            .update(cx, |input, cx| input.set_value(base, window, cx));
        draft.reset_endpoint(window, cx);
        cx.notify();
    }

    fn toggle_model_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = &mut self.ai_settings.provider else {
            return;
        };
        if draft.manual {
            draft.set_models(draft.models.clone(), window, cx);
        } else {
            draft.manual = true;
            cx.focus_view(&draft.model, window);
        }
        cx.notify();
    }

    fn add_provider_header(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = &mut self.ai_settings.provider else {
            return;
        };
        if draft.headers.len() >= 16 {
            return;
        }
        draft.invalidate_request();
        let header = HeaderInput::new(String::new(), false, window, cx);
        cx.focus_view(&header.name, window);
        draft.headers.push(header);
        cx.notify();
    }

    fn remove_provider_header(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(draft) = &mut self.ai_settings.provider
            && index < draft.headers.len()
        {
            draft.invalidate_request();
            draft.headers.remove(index);
            cx.notify();
        }
    }

    fn save_api_provider(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let catalog = cx.global::<AiProviders>();
        let Some(draft) = &mut self.ai_settings.provider else {
            return;
        };
        if catalog.saving || draft.saving || draft.request.is_some() {
            return;
        }
        let result = draft.entry(cx, true).and_then(|entry| {
            let window_edit = draft.window_edit(cx)?;
            save_entry(catalog, draft.original.as_ref(), entry, draft.active)
                .map(|next| (next, window_edit))
        });
        match result {
            Ok((next, window_edit)) => {
                draft.saving = true;
                draft.feedback = None;
                let id = draft.id.clone();
                self.persist_provider(next, Some(id), window_edit, window, cx);
            }
            Err(message) => draft.feedback = Some(AiFeedback::Error(message)),
        }
        cx.notify();
    }

    pub(super) fn activate_provider(
        &mut self,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(entry) = cx.global::<AiProviders>().provider_by_id(&id) else {
            return;
        };
        let Some(model) = entry.models.first().filter(|m| !m.trim().is_empty()) else {
            self.edit_provider(id, window, cx);
            return;
        };
        self.select_provider(ProviderChoice::api(id, model.clone()), window, cx);
    }

    pub(super) fn confirm_delete_provider(
        &mut self,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(entry) = cx.global::<AiProviders>().provider_by_id(&id) else {
            return;
        };
        let answer = crate::views::confirm::Confirm::new(
            IconName::Trash,
            tr("删除提供商？"),
            "",
            tr("删除"),
        )
        .panel(entry.name.clone())
        .warning(tr("删除后无法恢复。"))
        .danger()
        .open(window, cx);
        cx.spawn_in(window, async move |this, cx| {
            if answer.await.ok() == Some(true) {
                let _ = this.update_in(cx, |app, window, cx| {
                    let catalog = cx.global::<AiProviders>();
                    if catalog.provider_by_id(&id).as_ref() == Some(&entry)
                        && let Some(next) = remove_entry(catalog, &id)
                    {
                        app.persist_provider(next, None, None, window, cx);
                    }
                });
            }
        })
        .detach();
    }

    fn probe_provider(&mut self, kind: ProbeKind, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = &mut self.ai_settings.provider else {
            return;
        };
        if draft.request.is_some() || draft.saving {
            return;
        }
        let start = Instant::now();
        let request = draft
            .entry(cx, false)
            .and_then(|entry| resolve_request(&self.config_store, entry))
            .and_then(|entry| start_provider_models(entry).map_err(|e| e.to_string()));
        let job = match request {
            Ok(job) => job,
            Err(message) => {
                draft.feedback = Some(AiFeedback::Error(message));
                cx.notify();
                return;
            }
        };
        let id = Uuid::new_v4();
        draft.request = Some(Probe {
            id,
            kind,
            task: job.abort_handle(),
        });
        draft.feedback = None;
        cx.notify();
        cx.spawn_in(window, async move |app, cx| {
            let result = job
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r.map_err(|e| e.to_string()));
            let _ = app.update_in(cx, |app, window, cx| {
                if let Some(draft) = &mut app.ai_settings.provider {
                    draft.finish_request(id, result, start.elapsed().as_millis(), window, cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn test_saved_provider(
        &mut self,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.ai_settings.testing_provider.is_some() {
            return;
        }
        let Some(saved) = cx.global::<AiProviders>().provider_by_id(&id) else {
            return;
        };
        let revision = cx.global::<AiProviders>().revision(&id);
        let start = Instant::now();
        let job = match resolve_request(&self.config_store, saved.clone())
            .and_then(|entry| start_provider_models(entry).map_err(|e| e.to_string()))
        {
            Ok(job) => job,
            Err(message) => {
                self.ai_settings.show_result(AiFeedback::Error(message), cx);
                cx.notify();
                return;
            }
        };
        self.ai_settings.testing_provider = Some(id.clone());
        self.ai_settings.message = None;
        cx.notify();
        cx.spawn_in(window, async move |app, cx| {
            let result = job
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r.map_err(|e| e.to_string()));
            let _ = app.update(cx, |app, cx| {
                let form = &mut app.ai_settings;
                form.testing_provider = None;
                if form.mode_openai
                    && form.show_provider
                    && form.provider.is_none()
                    && cx.global::<AiProviders>().revision(&id) == revision
                    && cx.global::<AiProviders>().provider_by_id(&id).as_ref() == Some(&saved)
                {
                    let message = match result {
                        Ok(models) => AiFeedback::Tested(
                            saved.name,
                            models.len(),
                            start.elapsed().as_millis(),
                        ),
                        Err(message) => AiFeedback::Error(message),
                    };
                    form.show_result(message, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adding_a_second_provider_keeps_legacy_active_and_deletion_clears_the_last() {
        let mut catalog = AiProviders::default();
        catalog.current.mode = "openai".into();
        catalog.current.openai_model = "legacy-model".into();
        catalog.current.openai_base_url = "https://one.invalid/v1".into();
        catalog.current.has_openai_api_key = true;
        let new = AiApiProvider {
            id: "new".into(),
            base_url: "https://two.invalid/v1".into(),
            models: vec!["new-model".into()],
            ..Default::default()
        };
        catalog.current = save_entry(&catalog, None, new.clone(), false).unwrap();
        assert_eq!(catalog.current.providers.len(), 2);
        assert_eq!(
            catalog.current.active_provider_id,
            providers::DEFAULT_PROVIDER_ID
        );
        assert_eq!(catalog.current.openai_model, "legacy-model");
        assert!(catalog.current.providers[0].has_api_key);
        let mut changed = new.clone();
        changed.name = "edited".into();
        catalog.current = save_entry(&catalog, Some(&new), changed.clone(), true).unwrap();
        assert_eq!(catalog.current.openai_model, "new-model");
        assert!(save_entry(&catalog, Some(&new), changed, false).is_err());
        catalog.current = remove_entry(&catalog, "new").unwrap();
        assert_eq!(catalog.current.openai_model, "legacy-model");
        catalog.current = remove_entry(&catalog, providers::DEFAULT_PROVIDER_ID).unwrap();
        assert!(!catalog.has_configured_api());
        assert!(!catalog.using_openai());
    }
}
