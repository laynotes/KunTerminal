mod context;
mod investigation;
#[cfg(test)]
mod layout_tests;
mod provider_editor;
mod provider_list;
mod providers;

pub(crate) use context::context_settings;
pub(crate) use providers::{
    AiProviders, ProviderChoice, local_model_display_name, strip_legacy_agy_effort_suffix,
};

use gpui_kit::assets::IconName;
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::input::{Editor, EditorState, Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Disableable, Icon, Selectable, Sizable};
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, FontWeight, PathPromptOptions, PromptLevel, Role,
    SharedString, WeakEntity, Window, div, prelude::*, px, relative,
};
use kun_core::ConfigLoadResult;
use kun_core::ai::{
    BUILTIN_SKILLS, LOCAL_CLI_PRESETS, match_knowledge_docs, preferred_local_cli,
    start_probe_host_profile,
};
use kun_core::config::AiCollection;
use kun_proto::{AIProviderSettings, AiApiProvider};
use serde_json::{Value, json};
use uuid::Uuid;

use super::KunTerminalApp;
use crate::brand::Brand;
use crate::feedback::Timed;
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
    fn tab_id(self) -> &'static str {
        match self {
            Self::Skill => "ai-settings-skills",
            Self::Knowledge => "ai-settings-knowledge",
            Self::Memory => "ai-settings-memory",
        }
    }

    fn list_scroll_id(self) -> &'static str {
        match self {
            Self::Skill => "ai-skill-list-scroll",
            Self::Knowledge => "ai-knowledge-list-scroll",
            Self::Memory => "ai-memory-list-scroll",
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
    Tested(String, usize, u128),
    FoundCli(std::path::PathBuf),
    Error(String),
}

impl AiFeedback {
    fn text(&self) -> String {
        match self {
            Self::Success(label) => tr(label).to_owned(),
            Self::Fetched(count) if crate::i18n::english() => format!("Fetched {count} models"),
            Self::Fetched(count) => format!("已拉取 {count} 个模型"),
            Self::Tested(name, count, ms) if crate::i18n::english() => {
                format!("{name} · Model endpoint reachable in {ms} ms · {count} models")
            }
            Self::Tested(name, count, ms) => {
                format!("{name} · 模型接口连接成功 · {ms} ms · {count} 个模型")
            }
            Self::FoundCli(path) => format!("{} {}", tr("已找到本地 CLI"), path.display()),
            Self::Error(message) => crate::i18n::error(message),
        }
    }
}

pub(crate) struct AiSettingsUi {
    mode_openai: bool,
    provider: Option<provider_editor::ProviderDraft>,
    testing_provider: Option<String>,
    command: Entity<InputState>,
    detecting_cli: bool,
    asset: Asset,
    show_audit: bool,
    show_context: bool,
    context: context::ContextUi,
    investigation: investigation::InvestigationUi,
    entry_id: Option<String>,
    selected_builtin_skill: Option<String>,
    search: Entity<InputState>,
    name: Entity<InputState>,
    text: Entity<EditorState>,
    probing_host: Option<String>,
    message: Option<Timed<AiFeedback>>,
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
    fn show_result(&mut self, message: AiFeedback, cx: &mut Context<KunTerminalApp>) {
        self.message = Some(Timed::new(message, cx, |app| {
            app.ai_settings.message = None
        }));
    }

    pub(super) fn new(
        settings: &AIProviderSettings,
        window: &mut Window,
        cx: &mut Context<KunTerminalApp>,
    ) -> Self {
        let mut create = |value: String, placeholder: &'static str| {
            let field = cx.new(|cx| InputState::new(window, cx).default_value(value));
            crate::i18n::placeholder(&field, placeholder, window, cx);
            field
        };
        let command = create(
            settings.local_command.clone(),
            "留空自动检测，也可填写工具名或命令",
        );
        let name = create(String::new(), "名称");
        let search = create(String::new(), "搜索或测试中文检索…");
        let text = cx.new(|cx| EditorState::new(window, cx));
        cx.subscribe(&name, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        cx.subscribe(&search, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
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
            provider: None,
            testing_provider: None,
            command,
            detecting_cli: false,
            asset: Asset::Skill,
            show_audit: false,
            show_context: false,
            context: context::ContextUi::new(window, cx),
            investigation: investigation::InvestigationUi::new(window, cx),
            entry_id: None,
            selected_builtin_skill: None,
            search,
            name,
            text,
            probing_host: None,
            message: None,
            show_provider: true,
            editing_asset: false,
        }
    }

    pub(super) fn provider_editor_open(&self) -> bool {
        self.provider.is_some()
    }

    pub(super) fn select_memory_tab(&mut self) {
        self.show_provider = false;
        self.show_audit = false;
        self.show_context = false;
        self.asset = Asset::Memory;
    }
}

impl KunTerminalApp {
    pub(crate) fn reload_ai_provider_form(&mut self, cx: &App) {
        if self.ai_settings.show_provider {
            self.ai_settings.show_context = false;
            self.ai_settings.show_audit = false;
        }
        self.ai_settings.mode_openai = cx.global::<AiProviders>().using_openai();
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
                form.show_result(AiFeedback::Error(err.to_string()), cx);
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
                    form.show_result(
                        match result {
                            Ok(path) => AiFeedback::FoundCli(path),
                            Err(message) => AiFeedback::Error(message),
                        },
                        cx,
                    );
                }
                cx.notify();
                window.refresh();
            });
        })
        .detach();
    }

    fn save_ai_provider(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.ai_settings.mode_openai {
            return;
        }
        let command = self.ai_settings.command.read(cx).value().trim().to_owned();
        let mut next = cx.global::<AiProviders>().current.clone();
        next.mode = "local".into();
        if next.local_command != command {
            next.local_model.clear();
        }
        next.local_command = command;
        self.persist_provider(next, None, None, window, cx);
    }

    fn import_knowledge_markdown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let selection = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(tr("选择要导入的 Markdown 或文本知识文档").into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = selection.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let read_res = cx
                .background_executor()
                .spawn(async move {
                    let title = path
                        .file_stem()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "Imported Doc".into());
                    let body = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
                    Ok::<(String, String), String>((title, body))
                })
                .await;
            let _ = this.update_in(cx, |app, window, cx| match read_res {
                Ok((title, body)) => {
                    app.ai_settings.asset = Asset::Knowledge;
                    app.ai_settings.entry_id = None;
                    app.ai_settings.editing_asset = true;
                    app.ai_settings
                        .name
                        .update(cx, |inp, cx| inp.set_value(title, window, cx));
                    app.ai_settings
                        .text
                        .update(cx, |ed, cx| ed.set_value(body, window, cx));
                    app.save_asset(false, window, cx);
                }
                Err(err) => {
                    app.ai_settings.show_result(AiFeedback::Error(err), cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn probe_host_memory(&mut self, conn_id: String, host_name: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.ai_settings.probing_host.is_some() {
            return;
        }
        let Ok(job) = start_probe_host_profile(conn_id.clone()) else {
            return;
        };
        self.ai_settings.probing_host = Some(conn_id.clone());
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let res = match job.await {
                Ok(inner) => inner,
                Err(err) => Err(err.to_string()),
            };
            let _ = this.update_in(cx, |app, _window, cx| {
                app.ai_settings.probing_host = None;
                match res {
                    Ok(profile) => {
                        let stamp = jiff::Timestamp::now().to_string();
                        let save_res = app.config_store.update_ai_records(
                            AiCollection::ServerMemory,
                            |records| {
                                if let Some(existing) = records
                                    .iter_mut()
                                    .find(|v| v["connectionId"].as_str() == Some(conn_id.as_str()))
                                {
                                    if let Some(facts) = existing["facts"].as_object_mut()
                                        && let Some(probed) = profile.as_object()
                                    {
                                        for (k, v) in probed {
                                            facts.insert(k.clone(), v.clone());
                                        }
                                    }
                                    existing["updatedAt"] = json!(stamp);
                                } else {
                                    records.push(json!({
                                        "connectionId": conn_id,
                                        "host": host_name,
                                        "facts": profile,
                                        "updatedAt": stamp,
                                    }));
                                }
                            },
                        );
                        match save_res {
                            Ok(()) => {
                                app.config_info = app.config_store.load_readonly();
                                app.ai_settings
                                    .show_result(AiFeedback::Success("已采集并保存主机系统画像"), cx);
                            }
                            Err(err) => {
                                app.ai_settings
                                    .show_result(AiFeedback::Error(err.to_string()), cx);
                            }
                        }
                    }
                    Err(err) => app.ai_settings.show_result(AiFeedback::Error(err), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn select_asset(
        &mut self,
        asset: Asset,
        record: Option<Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ai_settings.asset = asset;
        self.ai_settings.selected_builtin_skill = None;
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
            self.ai_settings
                .show_result(AiFeedback::Error("请填写名称和内容。".into()), cx);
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
                let result = if delete {
                    "已删除条目"
                } else {
                    "已保存条目"
                };
                self.ai_settings
                    .show_result(AiFeedback::Success(result), cx);
            }
            Err(err) => self
                .ai_settings
                .show_result(AiFeedback::Error(err.to_string()), cx),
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
    let skills_count = BUILTIN_SKILLS.len() + info.state.custom_ai_skills.len();
    let kb_count = info.state.ai_knowledge_documents.len();
    let mem_count = info.state.ai_server_memories.len();

    div()
        .id("ai-settings-root")
        .flex_1()
        .min_h_0()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(14.0))
        .overflow_hidden()
        // Unified underline tab bar (matches Settings | Activity MCP tab style)
        .child(
            div()
                .id("ai-settings-tabs")
                .test_support()
                .role(Role::TabList)
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap_x(px(14.0))
                .flex_wrap()
                .border_b_1()
                .border_color(theme.line)
                .child(underline_tab(
                    "ai-settings-provider",
                    tr("模型服务").to_owned(),
                    form.show_provider && !form.show_audit,
                    &app,
                    theme,
                    |app, _, cx| {
                        app.ai_settings.show_provider = true;
                        app.ai_settings.show_audit = false;
                        app.ai_settings.show_context = false;
                        app.ai_settings.message = None;
                        cx.notify();
                    },
                ))
                .child(underline_tab(
                    "ai-settings-context",
                    tr("上下文与会话").to_owned(),
                    form.show_context,
                    &app,
                    theme,
                    |app, _, cx| app.select_ai_context(cx),
                ))
                .children(
                    [
                        (Asset::Skill, format!("{} ({skills_count})", tr("技能与模板"))),
                        (Asset::Knowledge, format!("{} ({kb_count})", tr("知识文档"))),
                        (Asset::Memory, format!("{} ({mem_count})", tr("主机记忆"))),
                    ]
                    .into_iter()
                    .map(|(asset, label)| {
                        underline_tab(
                            asset.tab_id(),
                            label,
                            !form.show_provider
                                && !form.show_audit
                                && !form.show_context
                                && form.asset == asset,
                            &app,
                            theme,
                            move |app, window, cx| {
                                if app.ai_settings.asset != asset {
                                    app.ai_settings.editing_asset = false;
                                    app.ai_settings.entry_id = None;
                                    app.ai_settings.selected_builtin_skill = None;
                                    app.ai_settings.asset = asset;
                                    app.ai_settings
                                        .search
                                        .update(cx, |inp, cx| inp.set_value("", window, cx));
                                }
                                app.ai_settings.show_provider = false;
                                app.ai_settings.show_audit = false;
                                app.ai_settings.show_context = false;
                                app.ai_settings.message = None;
                                cx.notify();
                            },
                        )
                    }),
                )
                .child(underline_tab(
                    "ai-settings-audit",
                    tr("通道与审计").to_owned(),
                    form.show_audit,
                    &app,
                    theme,
                    |app, _, cx| {
                        app.ai_settings.show_provider = false;
                        app.ai_settings.show_audit = true;
                        app.ai_settings.show_context = false;
                        app.ai_settings.investigation.show_policy = false;
                        app.refresh_ai_channel();
                        app.ai_settings.message = None;
                        cx.notify();
                    },
                )),
        )
        .child(if form.show_context {
            context::render(&form.context, &app, theme, cx)
        } else if form.show_audit {
            render_channel_and_audit(form, info, &app, theme)
        } else if form.show_provider {
            render_provider(form, &app, theme, cx)
        } else {
            render_assets(form, info, &app, theme, cx)
        })
        .children(form.message.as_deref().map(|message| {
            let text = message.text();
            let success = !matches!(message, AiFeedback::Error(_));
            enter_feedback(
                div()
                    .id("ai-settings-feedback")
                    .flex_shrink_0()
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
    let current = if catalog.local_unavailable() {
        catalog.label()
    } else if catalog.using_openai()
        && let Some(provider) = catalog.active_api()
        && !provider.name.trim().is_empty()
        && !catalog.current.openai_model.trim().is_empty()
    {
        format!(
            "{} {} · {}",
            tr("当前使用"),
            provider.name,
            catalog.current.openai_model
        )
    } else {
        format!("{} {}", tr("当前使用"), catalog.label())
    };
    let header = div()
        .flex_shrink_0()
        .px(px(14.0))
        .pt(px(14.0))
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(
            section_header(tr("AI 模型服务"), IconName::Bot, theme).child(
                div()
                    .text_size(px(11.0))
                    .text_color(theme.secondary_text())
                    .min_w_0()
                    .max_w(px(320.0))
                    .truncate()
                    .child(current),
            ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(18.0))
                .h(px(30.0))
                .border_b_1()
                .border_color(theme.line_soft)
                .children([(tr("本地 CLI"), false), (tr("API 提供商"), true)].map(
                    |(label, openai)| {
                        underline_tab(
                            label,
                            label.to_owned(),
                            form.mode_openai == openai,
                            app,
                            theme,
                            move |app, _, cx| {
                                app.ai_settings.mode_openai = openai;
                                app.ai_settings.message = None;
                                cx.notify();
                            },
                        )
                    },
                )),
        );
    card_frame(theme)
        .id("ai-provider-card")
        .test_support()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .child(header)
        .child(if form.mode_openai {
            provider_list::render(form, app, theme, cx)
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

    let mut body = div()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .px(px(14.0))
        .py(px(12.0))
        .flex()
        .flex_col()
        .gap(px(10.0));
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
    body = body.child(
        div().text_xs().text_color(theme.secondary_text()).child(tr(
            "本地 CLI 生成回答和工具请求。KunTerminal 按 AI 面板的权限和通道执行，无需配置 MCP。",
        )),
    );
    if let Some(option) = selected_local.cloned() {
        if !option.models.is_empty() {
            let option_command = option.command.to_owned();
            let context_model = catalog.local_context_model_name();
            let mut model_section = div()
                .flex()
                .flex_col()
                .gap(px(5.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.secondary_text())
                        .child(tr("模型"))
                        .when(!context_model.is_empty(), |row| {
                            let context_model = context_model.clone();
                            row.child(action_button(
                                compact_button("ai-local-model-context", tr("上下文与会话"))
                                    .ghost()
                                    .tooltip(context_model.clone()),
                                app,
                                move |app, window, cx| {
                                    app.select_ai_context(cx);
                                    app.edit_model_window(&context_model, window, cx);
                                },
                            ))
                        }),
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
                            let selected = !local_model.is_empty() && context_model == model.id;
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

    let footer = div()
        .flex_shrink_0()
        .px(px(14.0))
        .py(px(10.0))
        .border_t_1()
        .border_color(theme.line_soft)
        .flex()
        .items_center()
        .justify_end()
        .gap(px(8.0))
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
        ));

    div()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .flex()
        .flex_col()
        .overflow_hidden()
        .child(body.overflow_y_scrollbar().id("ai-local-provider-scroll"))
        .child(footer)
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
                    } else if catalog.scan_failed {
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
    let query = form.search.read(cx).value().trim().to_owned();
    let query_lower = query.to_lowercase();
    let can_save = !form.name.read(cx).value().trim().is_empty()
        && !form.text.read(cx).value().trim().is_empty();

    // Precompute filtered collections so fixed headers can display counts.
    let builtin_skills: Vec<_> = if kind == Asset::Skill {
        BUILTIN_SKILLS
            .iter()
            .filter(|s| {
                query_lower.is_empty()
                    || s.name.to_lowercase().contains(&query_lower)
                    || s.slash.to_lowercase().contains(&query_lower)
            })
            .collect()
    } else {
        Vec::new()
    };
    let custom_skills: Vec<_> = if kind == Asset::Skill {
        records
            .iter()
            .filter(|item| {
                query_lower.is_empty()
                    || item["name"]
                        .as_str()
                        .unwrap_or_default()
                        .to_lowercase()
                        .contains(&query_lower)
            })
            .collect()
    } else {
        Vec::new()
    };
    let scored_hits = if kind == Asset::Knowledge && !query.is_empty() {
        match_knowledge_docs(&query, None, None, records)
    } else {
        Vec::new()
    };
    let ssh_conns: Vec<_> = if kind == Asset::Memory {
        info.state
            .connections
            .iter()
            .filter(|c| !c.demo)
            .filter(|c| {
                query_lower.is_empty()
                    || c.name.to_lowercase().contains(&query_lower)
                    || c.host.to_lowercase().contains(&query_lower)
            })
            .collect()
    } else {
        Vec::new()
    };

    // Left column (Master list with pinned header/search and independent scroll area)
    let mut header = section_header(
        match kind {
            Asset::Skill => tr("技能与模板"),
            Asset::Knowledge => tr("知识文档"),
            Asset::Memory => tr("主机记忆"),
        },
        match kind {
            Asset::Skill => IconName::Zap,
            Asset::Knowledge => IconName::BookOpen,
            Asset::Memory => IconName::Server,
        },
        theme,
    );
    if kind == Asset::Skill {
        header = header.child(
            action_button(
                compact_button("ai-add-asset", tr("新建")).icon(IconName::Plus),
                app,
                move |app, window, cx| {
                    app.select_asset(kind, None, window, cx);
                    cx.focus_view(&app.ai_settings.name, window);
                },
            )
            .flex_shrink_0(),
        );
    } else if kind == Asset::Memory {
        header = header.child(
            div()
                .flex_shrink_0()
                .text_size(px(11.0))
                .text_color(theme.secondary_text())
                .child(ssh_conns.len().to_string()),
        );
    }

    let mut left_header = div()
        .id("ai-assets-list-header")
        .test_support()
        .flex_shrink_0()
        .px(px(14.0))
        .pt(px(12.0))
        .pb(px(10.0))
        .flex()
        .flex_col()
        .gap(px(8.0))
        .border_b_1()
        .border_color(theme.line_soft)
        .child(header);
    if kind == Asset::Knowledge {
        left_header = left_header.child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(
                    action_button(
                        compact_button("ai-import-md", tr("导入 .md")).icon(IconName::Download),
                        app,
                        |app, window, cx| app.import_knowledge_markdown(window, cx),
                    )
                    .flex_1()
                    .min_w_0(),
                )
                .child(
                    action_button(
                        compact_button("ai-add-asset", tr("新建")).icon(IconName::Plus),
                        app,
                        move |app, window, cx| {
                            app.select_asset(kind, None, window, cx);
                            cx.focus_view(&app.ai_settings.name, window);
                        },
                    )
                    .flex_1()
                    .min_w_0(),
                ),
        );
    }
    left_header = left_header.child(
        Input::new(&form.search)
            .small()
            .aria_label(tr("搜索")),
    );
    if kind == Asset::Knowledge && !query.is_empty() {
        left_header = left_header.child(
            div()
                .px(px(7.0))
                .py(px(4.0))
                .rounded(px(5.0))
                .bg(theme.primary_soft)
                .text_color(theme.accent_text())
                .text_size(px(10.5))
                .child(format!(
                    "{}：{} {}",
                    tr("中英文检索测试命中"),
                    scored_hits.len(),
                    tr("篇文档")
                )),
        );
    }

    let mut list = div()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .px(px(14.0))
        .py(px(10.0))
        .flex()
        .flex_col()
        .gap(px(6.0));

    match kind {
        Asset::Skill => {
            list = list.child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .text_size(px(10.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.secondary_text())
                    .child(div().min_w_0().truncate().child(tr("内置模板（可复制为自定义）")))
                    .child(div().flex_shrink_0().child(builtin_skills.len().to_string())),
            );
            for skill in builtin_skills {
                let selected = form.selected_builtin_skill.as_deref() == Some(skill.id);
                let sid = skill.id.to_owned();
                list = list.child(
                    action_button(
                        list_button(
                            SharedString::from(format!("ai-builtin-skill-{}", skill.id)),
                            format!("{}  ·  {}", tr(skill.name), skill.slash),
                            Some(IconName::Zap),
                        )
                        .w_full()
                        .selected(selected)
                        .when(selected, |el| {
                            el.bg(theme.primary_soft).text_color(theme.accent_text())
                        }),
                        app,
                        move |app, _, cx| {
                            app.ai_settings.selected_builtin_skill = Some(sid.clone());
                            app.ai_settings.editing_asset = false;
                            app.ai_settings.entry_id = None;
                            cx.notify();
                        },
                    )
                    .flex_shrink_0(),
                );
            }
            list = list.child(
                div()
                    .flex_shrink_0()
                    .pt(px(6.0))
                    .border_t_1()
                    .border_color(theme.line_soft)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .text_size(px(10.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.secondary_text())
                    .child(div().min_w_0().truncate().child(tr("自定义技能")))
                    .child(div().flex_shrink_0().child(custom_skills.len().to_string())),
            );
            if records.is_empty() {
                list = list.child(
                    div()
                        .flex_shrink_0()
                        .text_xs()
                        .text_color(theme.secondary_text())
                        .child(tr("暂无自定义技能")),
                );
            }
            for item in custom_skills {
                let record = item.clone();
                let label = item["name"].as_str().unwrap_or_default().to_owned();
                let id = item["id"].as_str().unwrap_or_default();
                let selected = form.entry_id.as_deref() == Some(id) && form.editing_asset;
                list = list.child(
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
                        move |app, window, cx| {
                            app.select_asset(kind, Some(record.clone()), window, cx)
                        },
                    )
                    .flex_shrink_0(),
                );
            }
        }
        Asset::Knowledge => {
            if records.is_empty() {
                list = list.child(
                    div()
                        .flex_shrink_0()
                        .text_xs()
                        .text_color(theme.secondary_text())
                        .child(tr("暂无知识文档，可新建或直接导入 .md")),
                );
            }
            for item in records {
                let record = item.clone();
                let title = item["title"].as_str().unwrap_or_default().to_owned();
                let id = item["id"].as_str().unwrap_or_default();
                let hit_score = scored_hits
                    .iter()
                    .find(|h| h.title == title.as_str())
                    .map(|h| h.score);
                let label = match hit_score {
                    Some(score) => format!("{title}  [命中 {score}]"),
                    None => title,
                };
                let selected = form.entry_id.as_deref() == Some(id) && form.editing_asset;
                list = list.child(
                    action_button(
                        list_button(
                            SharedString::from(format!("ai-entry-{id}")),
                            label,
                            Some(IconName::BookOpen),
                        )
                        .w_full()
                        .selected(selected)
                        .when(selected, |el| {
                            el.bg(theme.primary_soft).text_color(theme.accent_text())
                        }),
                        app,
                        move |app, window, cx| {
                            app.select_asset(kind, Some(record.clone()), window, cx)
                        },
                    )
                    .flex_shrink_0(),
                );
            }
        }
        Asset::Memory => {
            if ssh_conns.is_empty() {
                list = list.child(
                    div()
                        .flex_shrink_0()
                        .text_xs()
                        .text_color(theme.secondary_text())
                        .child(tr("暂无已保存的 SSH 连接")),
                );
            }
            for conn in ssh_conns {
                let conn_id = conn.id.clone();
                let conn_name = if conn.name.trim().is_empty() {
                    conn.host.clone()
                } else {
                    conn.name.clone()
                };
                let existing = records
                    .iter()
                    .find(|v| v["connectionId"].as_str() == Some(conn_id.as_str()))
                    .cloned();
                let has_mem = existing.is_some();
                let label = if conn.marks.production {
                    format!("{conn_name}  [{}]", tr("生产"))
                } else if has_mem {
                    format!("{conn_name}  ●")
                } else {
                    conn_name.clone()
                };
                let selected =
                    form.entry_id.as_deref() == Some(conn_id.as_str()) && form.editing_asset;
                list = list.child(
                    action_button(
                        list_button(
                            SharedString::from(format!("ai-mem-host-{conn_id}")),
                            label,
                            Some(IconName::Server),
                        )
                        .w_full()
                        .selected(selected)
                        .when(selected, |el| {
                            el.bg(theme.primary_soft).text_color(theme.accent_text())
                        }),
                        app,
                        move |app, window, cx| {
                            let rec = existing.clone().unwrap_or_else(|| {
                                json!({
                                    "connectionId": conn_id,
                                    "host": conn_name,
                                    "facts": { "notes": "" }
                                })
                            });
                            app.select_asset(Asset::Memory, Some(rec), window, cx);
                        },
                    )
                    .flex_shrink_0(),
                );
            }
        }
    }

    let left = card_frame(theme)
        .id("ai-assets-list-card")
        .test_support()
        .w(px(280.0))
        .h_full()
        .min_h_0()
        .flex_shrink_0()
        .child(left_header)
        .child(list.overflow_y_scrollbar().id(kind.list_scroll_id()));

    // Right column (Detail / Editor with pinned header/footer)
    let mut right = card_frame(theme)
        .id("ai-assets-detail-card")
        .test_support()
        .flex_1()
        .h_full()
        .min_h_0()
        .min_w_0();
    if kind == Asset::Skill
        && let Some(builtin_id) = form.selected_builtin_skill.as_deref()
        && let Some(skill) = BUILTIN_SKILLS.iter().find(|s| s.id == builtin_id)
    {
        let copy_name = format!("{} (自定义)", tr(skill.name));
        let copy_body = skill.instructions.to_owned();
        let detail_header = div()
            .id("ai-assets-detail-header")
            .test_support()
            .flex_shrink_0()
            .px(px(14.0))
            .pt(px(12.0))
            .pb(px(10.0))
            .border_b_1()
            .border_color(theme.line_soft)
            .child(
                section_header(tr(skill.name), IconName::Zap, theme).child(
                    action_button(
                        compact_button("ai-copy-builtin", tr("复制为自定义技能"))
                            .primary()
                            .icon(IconName::CopyPlus),
                        app,
                        move |app, window, cx| {
                            app.select_asset(Asset::Skill, None, window, cx);
                            app.ai_settings.name.update(cx, |inp, cx| {
                                inp.set_value(copy_name.clone(), window, cx)
                            });
                            app.ai_settings.text.update(cx, |ed, cx| {
                                ed.set_value(copy_body.clone(), window, cx)
                            });
                            cx.focus_view(&app.ai_settings.name, window);
                        },
                    )
                    .flex_shrink_0(),
                ),
            );
        let detail_body = div()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .px(px(14.0))
            .py(px(12.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .px(px(6.0))
                            .py(px(2.0))
                            .rounded(px(4.0))
                            .bg(theme.primary_soft)
                            .text_color(theme.accent_text())
                            .font_family("monospace")
                            .text_xs()
                            .child(skill.slash),
                    )
                    .child(
                        div()
                            .px(px(6.0))
                            .py(px(2.0))
                            .rounded(px(4.0))
                            .bg(theme.canvas)
                            .border_1()
                            .border_color(theme.line)
                            .text_xs()
                            .text_color(theme.secondary_text())
                            .child(tr(skill.permission_hint)),
                    ),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .whitespace_normal()
                    .text_xs()
                    .text_color(theme.secondary_text())
                    .child(tr(skill.description)),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .p(px(10.0))
                    .rounded(px(7.0))
                    .bg(theme.canvas)
                    .border_1()
                    .border_color(theme.line_soft)
                    .whitespace_normal()
                    .font_family("monospace")
                    .text_xs()
                    .child(skill.instructions),
            );
        right = right.child(detail_header).child(
            detail_body
                .overflow_y_scrollbar()
                .id("ai-skill-builtin-detail-scroll"),
        );
    } else if form.editing_asset {
        let mut header = section_header(
            if form.entry_id.is_some() {
                tr("编辑条目")
            } else {
                tr("新建条目")
            },
            IconName::Pencil,
            theme,
        );
        if kind == Asset::Memory
            && let Some(conn_id) = form.entry_id.clone()
        {
            let host_name = info
                .state
                .connections
                .iter()
                .find(|c| c.id == conn_id)
                .map(|c| c.name.clone())
                .unwrap_or_else(|| conn_id.clone());
            let probing = form.probing_host.as_deref() == Some(conn_id.as_str());
            header = header.child(
                action_button(
                    compact_button("ai-probe-host", tr("自动采集画像"))
                        .icon(IconName::RefreshCw)
                        .loading(probing)
                        .disabled(form.probing_host.is_some()),
                    app,
                    move |app, window, cx| {
                        app.probe_host_memory(conn_id.clone(), host_name.clone(), window, cx);
                    },
                )
                .flex_shrink_0(),
            );
        }
        let detail_header = div()
            .id("ai-assets-detail-header")
            .test_support()
            .flex_shrink_0()
            .px(px(14.0))
            .pt(px(12.0))
            .pb(px(10.0))
            .border_b_1()
            .border_color(theme.line_soft)
            .child(header);

        let mut form_body = div()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .px(px(14.0))
            .py(px(12.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .overflow_hidden();

        // Show auto-probed system profile tiles for Host Memory
        if kind == Asset::Memory
            && let Some(conn_id) = form.entry_id.as_deref()
            && let Some(rec) = records
                .iter()
                .find(|v| v["connectionId"].as_str() == Some(conn_id))
        {
            let os = rec["facts"]["os"].as_str().unwrap_or("-");
            let kernel = rec["facts"]["kernel"].as_str().unwrap_or("-");
            let runtime = rec["facts"]["runtime"].as_str().unwrap_or("-");
            form_body = form_body.child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .flex_wrap()
                    .gap(px(8.0))
                    .children(
                        [(tr("操作系统"), os), (tr("内核"), kernel), (tr("运行时"), runtime)]
                            .into_iter()
                            .map(|(k, v)| {
                                div()
                                    .flex_1()
                                    .min_w(px(120.0))
                                    .p(px(8.0))
                                    .rounded(px(6.0))
                                    .bg(theme.canvas)
                                    .border_1()
                                    .border_color(theme.line_soft)
                                    .child(
                                        div()
                                            .text_size(px(10.0))
                                            .text_color(theme.secondary_text())
                                            .child(k),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_family("monospace")
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .truncate()
                                            .child(v.to_owned()),
                                    )
                            }),
                    ),
            );
        }

        if kind != Asset::Memory {
            form_body = form_body.child(div().flex_shrink_0().child(field(
                tr("名称"),
                Input::new(&form.name).aria_label(tr("名称")),
                theme,
            )));
        }

        let editor_label = if kind == Asset::Memory {
            tr("运维备注与禁忌（自动注入该主机的每次 AI 对话）")
        } else {
            tr("内容（Markdown）")
        };
        form_body = form_body.child(
            div()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .flex_shrink_0()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.secondary_text())
                        .child(editor_label),
                )
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .min_w_0()
                        .overflow_hidden()
                        .child(Editor::new(&form.text).h(relative(1.0))),
                ),
        );

        let detail_footer = div()
            .id("ai-assets-detail-footer")
            .test_support()
            .flex_shrink_0()
            .px(px(14.0))
            .py(px(10.0))
            .border_t_1()
            .border_color(theme.line_soft)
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
            ));

        right = right
            .child(detail_header)
            .child(form_body)
            .child(detail_footer);
    } else {
        right = right.child(
            div()
                .flex_1()
                .min_h_0()
                .p(px(16.0))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(8.0))
                .child(icon_tile(theme, IconName::Layers))
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.secondary_text())
                        .child(match kind {
                            Asset::Skill => tr("从左侧选择内置模板或自定义技能，或点击「新建」"),
                            Asset::Knowledge => tr("从左侧选择知识文档，或导入本地 Markdown 手册"),
                            Asset::Memory => tr("从左侧选择一个已保存的 SSH 连接，查看或自动采集主机记忆"),
                        }),
                ),
        );
    }

    div()
        .id("ai-assets-split")
        .flex_1()
        .min_h_0()
        .min_w_0()
        .flex()
        .items_stretch()
        .gap(px(12.0))
        .overflow_hidden()
        .child(left)
        .child(right)
        .into_any_element()
}

const AUDIT_TIME_WIDTH: f32 = 136.0;

// Parse the offset before formatting. Cutting off the suffix turns a UTC
// instant into a misleading wall clock time and loses day rollovers.
fn local_audit_time(raw: &str, zone: &jiff::tz::TimeZone) -> String {
    raw.trim()
        .parse::<jiff::Timestamp>()
        .map(|stamp| {
            stamp.to_zoned_datetime(zone.clone())
                .strftime("%Y-%m-%d %H:%M:%S")
                .to_string()
        })
        .unwrap_or_else(|_| "—".to_owned())
}

fn render_channel_and_audit(
    form: &AiSettingsUi,
    info: &ConfigLoadResult,
    app: &WeakEntity<KunTerminalApp>,
    theme: &KunTheme,
) -> AnyElement {
    let audits = &info.state.ai_audit_records;
    let matrix = [
        (
            tr("常规只读探测（df / ps / read_file）"),
            tr("逐次确认"),
            tr("自动执行"),
            tr("自动执行"),
        ),
        (
            tr("自主提权只读（sudo / su 查日志）"),
            tr("逐次确认"),
            tr("可按任务授权"),
            tr("自动执行"),
        ),
        (
            tr("文件写入（含 Diff）"),
            tr("逐次确认"),
            tr("逐次确认"),
            tr("逐次确认"),
        ),
        (
            tr("高危破坏命令（rm -rf / mkfs）"),
            tr("强制确认"),
            tr("强制确认"),
            tr("强制确认"),
        ),
    ];
    let policy_card = card_frame(theme)
        .id("ai-channel-policy-card")
        .test_support()
        .flex_shrink_0()
        .p(px(14.0))
        .gap(px(8.0))
        .child(section_header(
            tr("内置工具的执行通道与提权策略"),
            IconName::ShieldAlert,
            theme,
        ).child(investigation::switch_view(app, false)))
        .child(
            div()
                .text_xs()
                .text_color(theme.secondary_text())
                .child(tr(
                    "内置 AI 独立审批和审计，不继承外部 MCP 权限。生产保护在标准模式下默认开启，放开模式下默认关闭。开启后，生产主机变更和提权需先确认，可按审批卡提示授权本次任务。",
                )),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .pb(px(4.0))
                .border_b_1()
                .border_color(theme.line_soft)
                .text_size(px(10.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.secondary_text())
                .child(div().flex_1().min_w_0().child(tr("操作类型")))
                .child(div().w(px(88.0)).flex_shrink_0().child(tr("严格")))
                .child(div().w(px(126.0)).flex_shrink_0().child(tr("标准（默认）")))
                .child(div().w(px(96.0)).flex_shrink_0().child(tr("放开"))),
        )
        .children(
            matrix
                .into_iter()
                .enumerate()
                .map(|(idx, (op, strict, standard, open))| {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .py(px(5.0))
                        .when(idx < 3, |el| {
                            el.border_b_1().border_color(theme.line_soft)
                        })
                        .text_xs()
                        .child(div().flex_1().min_w_0().font_weight(FontWeight::MEDIUM).child(op))
                        .child(
                            div()
                                .w(px(88.0))
                                .flex_shrink_0()
                                .text_color(theme.secondary_text())
                                .child(strict),
                        )
                        .child(
                            div()
                                .w(px(126.0))
                                .flex_shrink_0()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.accent_text())
                                .child(standard),
                        )
                        .child(
                            div()
                                .w(px(96.0))
                                .flex_shrink_0()
                                .text_color(theme.secondary_text())
                                .child(open),
                        )
                }),
        );

    let mut audit_header = div()
        .id("ai-audit-card-header")
        .test_support()
        .flex_shrink_0()
        .px(px(14.0))
        .pt(px(12.0))
        .pb(px(8.0))
        .flex()
        .flex_col()
        .gap(px(8.0))
        .border_b_1()
        .border_color(theme.line_soft)
        .child(
            section_header(tr("最近 AI 运维审计记录"), IconName::Activity, theme).when(
                !audits.is_empty(),
                |el| {
                    el.child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(11.0))
                            .text_color(theme.secondary_text())
                            .child(format!("{} {}", audits.len(), tr("条记录"))),
                    )
                },
            ),
        );
    if !audits.is_empty() {
        audit_header = audit_header.child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .text_size(px(10.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.secondary_text())
                .child(
                    div()
                        .w(px(AUDIT_TIME_WIDTH))
                        .flex_shrink_0()
                        .child(tr("本地时间")),
                )
                .child(div().w(px(96.0)).flex_shrink_0().child(tr("主机")))
                .child(div().flex_1().min_w_0().child(tr("执行命令")))
                .child(div().w(px(64.0)).flex_shrink_0().text_right().child(tr("耗时"))),
        );
    }

    let mut audit_card = card_frame(theme)
        .id("ai-audit-card")
        .test_support()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .child(audit_header);

    if audits.is_empty() {
        audit_card = audit_card.child(
            div()
                .flex_1()
                .min_h_0()
                .p(px(16.0))
                .flex()
                .items_center()
                .justify_center()
                .text_xs()
                .text_color(theme.secondary_text())
                .child(tr("暂无审计记录。AI 通过后台通道或终端执行的操作将自动汇总于此。")),
        );
    } else {
        let row_hover = theme.surface_hover;
        let mut rows = div()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .px(px(8.0))
            .py(px(6.0))
            .flex()
            .flex_col()
            .gap(px(2.0));
        let local_zone = jiff::tz::TimeZone::system();
        for (idx, rec) in audits.iter().rev().take(200).enumerate() {
            let cmd = rec["command"].as_str().unwrap_or_default().to_owned();
            let host = rec["host"].as_str().unwrap_or("-").to_owned();
            let switched = rec["switchedUser"].as_str().map(str::to_owned);
            let created_at = rec["createdAt"].as_str().unwrap_or_default();
            let ts = local_audit_time(created_at, &local_zone);
            let ms = rec["durationMs"].as_u64();
            rows = rows.child(
                div()
                    .id(SharedString::from(format!("ai-audit-row-{idx}")))
                    .test_support()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .px(px(6.0))
                    .py(px(5.0))
                    .rounded(px(4.0))
                    .when(idx > 0, |el| {
                        el.border_t_1().border_color(theme.line_soft)
                    })
                    .hover(move |style| style.bg(row_hover))
                    .text_xs()
                    .child(
                        div()
                            .id(SharedString::from(format!("ai-audit-time-{idx}")))
                            .w(px(AUDIT_TIME_WIDTH))
                            .flex_shrink_0()
                            .font_family("monospace")
                            .text_size(px(11.0))
                            .text_color(theme.secondary_text())
                            .whitespace_nowrap()
                            .aria_label(ts.clone())
                            .when(!created_at.is_empty(), |el| {
                                let original = created_at.to_owned();
                                el.tooltip(move |window, cx| {
                                    Tooltip::new(original.clone()).build(window, cx)
                                })
                            })
                            .child(ts)
                            .test_support(),
                    )
                    .child(
                        div()
                            .w(px(96.0))
                            .flex_shrink_0()
                            .font_weight(FontWeight::SEMIBOLD)
                            .truncate()
                            .child(host),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_family("monospace")
                            .truncate()
                            .child(cmd),
                    )
                    .when_some(switched, |el, user| {
                        el.child(
                            div()
                                .flex_shrink_0()
                                .px(px(5.0))
                                .py(px(1.0))
                                .rounded(px(4.0))
                                .bg(theme.warning_soft)
                                .text_color(theme.warning_text())
                                .text_size(px(10.0))
                                .child(format!("→ {user}")),
                        )
                    })
                    .child(
                        div()
                            .w(px(64.0))
                            .flex_shrink_0()
                            .text_right()
                            .text_size(px(10.5))
                            .text_color(theme.secondary_text())
                            .child(ms.map(|v| format!("{v} ms")).unwrap_or_default()),
                    ),
            );
        }
        audit_card = audit_card.child(rows.overflow_y_scrollbar().id("ai-audit-list-scroll"));
    }

    div()
        .id("ai-audit-view")
        .flex_1()
        .min_h_0()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .overflow_hidden()
        .child(if form.investigation.show_policy {
            policy_card.into_any_element()
        } else {
            investigation::render(
                &form.investigation,
                info.state.settings.ai_investigation,
                app,
                theme,
            )
        })
        .child(audit_card)
        .into_any_element()
}

fn card_frame(theme: &KunTheme) -> gpui_kit::Div {
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .overflow_hidden()
        .bg(theme.surface)
        .border_1()
        .border_color(theme.line)
        .rounded(px(7.0))
}

fn section_header(title: &'static str, icon: IconName, theme: &KunTheme) -> gpui_kit::Div {
    div()
        .min_w_0()
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap(px(8.0))
        .child(icon_tile(theme, icon))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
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

fn underline_tab(
    id: &'static str,
    label: String,
    selected: bool,
    app: &WeakEntity<KunTerminalApp>,
    theme: &KunTheme,
    act: impl Fn(&mut KunTerminalApp, &mut Window, &mut Context<KunTerminalApp>) + 'static,
) -> impl IntoElement {
    let hover_text = theme.text;
    let app = app.clone();
    gpui_kit::base::Button::new(id)
        .role(Role::Tab)
        .selected(selected)
        .accessibility_label(label.clone())
        .h(px(30.))
        .flex_shrink_0()
        .px(px(2.0))
        .flex()
        .items_center()
        .justify_center()
        .border_b_2()
        .border_color(if selected {
            theme.primary
        } else {
            gpui_kit::transparent_black()
        })
        .text_xs()
        .font_weight(if selected {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::MEDIUM
        })
        .text_color(if selected {
            theme.accent_text()
        } else {
            theme.secondary_text()
        })
        .cursor_pointer()
        .hover(move |style| style.text_color(hover_text))
        .child(label)
        .on_click(move |_, window, cx| {
            let _ = app.update(cx, |app, cx| act(app, window, cx));
        })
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
