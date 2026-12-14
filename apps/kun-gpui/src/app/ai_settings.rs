mod providers;

pub(crate) use providers::{AiProviders, ProviderChoice};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::input::{
    Editor, EditorState, Input, InputContentType, InputEvent, InputState,
};
use gpui_kit::component::{Disableable, Icon, Selectable};
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, FontWeight, PromptLevel, Role, SharedString,
    WeakEntity, Window, div, prelude::*, px,
};
use kun_core::ConfigLoadResult;
use kun_core::ai::{LOCAL_CLI_PRESETS, preferred_local_cli};
use kun_core::config::AiCollection;
use kun_proto::AIProviderSettings;
use serde_json::{Value, json};
use uuid::Uuid;

use super::KunTerminalApp;
use crate::i18n::tr;
use crate::theme::KunTheme;
use crate::views::controls::{self, Button, compact_button, icon_button, icon_tile, list_button};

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
    FoundCli(std::path::PathBuf),
    Error(String),
}

impl AiFeedback {
    fn text(&self) -> String {
        match self {
            Self::Success(label) => tr(label).to_owned(),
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
    asset: Asset,
    entry_id: Option<String>,
    name: Entity<InputState>,
    text: Entity<EditorState>,
    message: Option<AiFeedback>,
    pub(super) show_provider: bool,
    editing_asset: bool,
}

impl AiSettingsUi {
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
        let base_url = create(settings.openai_base_url.clone(), "https://api.openai.com");
        let model = create(settings.openai_model.clone(), "OpenAI 模型");
        let key = create(String::new(), "API 密钥（留空保留已保存的密钥）");
        let command = create(
            settings.local_command.clone(),
            "留空自动检测，也可填写工具名或命令",
        );
        let name = create(String::new(), "名称或连接 ID");
        let text = cx.new(|cx| EditorState::new(window, cx));
        for field in [&base_url, &model, &key, &name] {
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
            images: settings.openai_multi_modal,
            base_url,
            model,
            key,
            command,
            detecting_cli: false,
            asset: Asset::Skill,
            entry_id: None,
            name,
            text,
            message: None,
            show_provider: true,
            editing_asset: false,
        }
    }
}

impl KunTerminalApp {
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
        let form = &self.ai_settings;
        let model = form.model.read(cx).value().trim().to_owned();
        let mut models = cx.global::<AiProviders>().models();
        if !model.is_empty() && !models.contains(&model) {
            models.push(model.clone());
        }
        let provider = AIProviderSettings {
            mode: if form.mode_openai { "openai" } else { "local" }.into(),
            openai_multi_modal: form.images,
            openai_api_key: form.key.read(cx).value().trim().to_owned(),
            openai_base_url: form.base_url.read(cx).value().trim().to_owned(),
            openai_model: model,
            openai_models: models,
            local_command: form.command.read(cx).value().trim().to_owned(),
        };
        self.persist_provider(provider, true, window, cx);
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
                    theme.success_soft
                } else {
                    theme.danger_soft
                })
                .text_color(if success {
                    theme.success_text()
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
                .child(div().min_w_0().flex_1().child(text))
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
    let active = &catalog.current;
    let using_openai = catalog.using_openai();
    let changed = using_openai != form.mode_openai
        || active.openai_multi_modal != form.images
        || active.openai_base_url != form.base_url.read(cx).value().trim()
        || active.openai_model != form.model.read(cx).value().trim()
        || active.local_command != form.command.read(cx).value().trim()
        || !form.key.read(cx).value().trim().is_empty();
    let ready = !form.mode_openai || !form.model.read(cx).value().trim().is_empty();
    card(theme)
        .child(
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
        )
        .child(
            div().flex().items_center().gap(px(6.0)).children(
                [
                    (tr("本地 CLI"), false, IconName::Terminal),
                    ("OpenAI", true, IconName::Cloud),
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
                            cx.notify();
                        },
                    )
                    .disabled(catalog.saving)
                }),
            ),
        )
        .when(form.mode_openai, |el| {
            el.child(field(
                tr("服务地址"),
                Input::new(&form.base_url)
                    .disabled(catalog.saving)
                    .aria_label(tr("OpenAI 服务地址")),
                theme,
            ))
            .child(field(
                tr("模型"),
                Input::new(&form.model)
                    .disabled(catalog.saving)
                    .aria_label(tr("OpenAI 模型")),
                theme,
            ))
            .child(field(
                tr("API 密钥"),
                Input::new(&form.key)
                    .disabled(catalog.saving)
                    .content_type(InputContentType::Password)
                    .mask_toggle()
                    .aria_label(tr("OpenAI API 密钥")),
                theme,
            ))
            .child(
                tab(
                    "ai-images",
                    tr("图片输入"),
                    IconName::Image,
                    form.images,
                    app,
                    theme,
                    |app, _, cx| {
                        app.ai_settings.images = !app.ai_settings.images;
                        cx.notify();
                    },
                )
                .disabled(catalog.saving),
            )
        })
        .when(!form.mode_openai, |el| {
            let command = form.command.read(cx).value();
            let custom = !command.trim().is_empty() && !providers::is_preset(command.trim());
            el.child(field(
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
                                .icon(IconName::Search)
                                .loading(form.detecting_cli)
                                .disabled(catalog.scanning || catalog.saving),
                            app,
                            |app, window, cx| app.detect_local_cli(window, cx),
                        ))
                    }),
                theme,
            ))
            .child(local_presets(command.trim(), catalog, app, theme))
        })
        .child(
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
                        .disabled(!changed || !ready),
                    app,
                    |app, window, cx| app.save_ai_provider(window, cx),
                )),
        )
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
                        compact_button(label, format!("{label}  ·  {status}"))
                            .h(px(32.0))
                            .tooltip(tooltip)
                            .selected(selected)
                            .toggled(selected)
                            .when(selected, |el| {
                                el.bg(theme.primary_soft)
                                    .border_color(theme.primary)
                                    .text_color(theme.accent_text())
                            })
                            .disabled(catalog.scanning || catalog.saving || path.is_none()),
                        app,
                        move |app, window, cx| {
                            app.select_provider(ProviderChoice::Local(command.into()), window, cx);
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
                            .gap(px(5.0))
                            .when(form.entry_id.is_some(), |el| {
                                el.child(action_button(
                                    icon_button("delete-asset", IconName::Trash, tr("删除条目"))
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
    icon: IconName,
    selected: bool,
    app: &WeakEntity<KunTerminalApp>,
    theme: &KunTheme,
    act: impl Fn(&mut KunTerminalApp, &mut Window, &mut Context<KunTerminalApp>) + 'static,
) -> Button {
    action_button(
        compact_button(id, label)
            .icon(icon)
            .selected(selected)
            .when(selected, |el| {
                el.bg(theme.primary_soft)
                    .text_color(theme.accent_text())
                    .border_color(theme.primary)
            }),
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
