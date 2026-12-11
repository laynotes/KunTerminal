use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{
    Editor, EditorState, Input, InputContentType, InputEvent, InputState,
};
use gpui_kit::component::{Disableable, Icon, Selectable};
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, FontWeight, PromptLevel, SharedString,
    WeakEntity, Window, div, prelude::*, px,
};
use kun_core::ConfigLoadResult;
use kun_core::config::AiCollection;
use kun_proto::AIProviderSettings;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{Feedback, KunTerminalApp};
use crate::theme::KunTheme;
use crate::views::controls::{compact_button, icon_button, icon_tile, list_button};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Asset {
    Skill,
    Knowledge,
    Memory,
}

impl Asset {
    fn label(self) -> &'static str {
        match self {
            Self::Skill => "自定义 Skill",
            Self::Knowledge => "知识文档",
            Self::Memory => "主机记忆",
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

pub(crate) struct AiSettingsUi {
    mode_openai: bool,
    images: bool,
    base_url: Entity<InputState>,
    model: Entity<InputState>,
    key: Entity<InputState>,
    command: Entity<InputState>,
    asset: Asset,
    entry_id: Option<String>,
    name: Entity<InputState>,
    text: Entity<EditorState>,
    message: Option<Feedback>,
    pub(super) show_provider: bool,
    editing_asset: bool,
}

impl AiSettingsUi {
    pub(super) fn new(
        settings: &AIProviderSettings,
        window: &mut Window,
        cx: &mut Context<KunTerminalApp>,
    ) -> Self {
        let mut create = |value: String, placeholder| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value(value)
                    .placeholder(placeholder)
            })
        };
        let base_url = create(settings.openai_base_url.clone(), "https://api.openai.com");
        let model = create(settings.openai_model.clone(), "OpenAI model");
        let key = create(String::new(), "API Key（留空保留已保存的密钥）");
        let command = create(
            settings.local_command.clone(),
            "支持标准输入的本地命令，例如 codex exec -",
        );
        let name = create(String::new(), "名称或连接 ID");
        let text = cx.new(|cx| EditorState::new(window, cx));
        for field in [&base_url, &model, &key, &command, &name] {
            cx.subscribe(field, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            })
            .detach();
        }
        cx.observe(&text, |_, _, cx| cx.notify()).detach();
        Self {
            mode_openai: settings.mode == "openai",
            images: settings.openai_multi_modal,
            base_url,
            model,
            key,
            command,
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
    fn save_ai_provider(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let form = &self.ai_settings;
        let previous = &self.config_info.state.settings.ai;
        let model = form.model.read(cx).value().trim().to_owned();
        let mut models = previous.openai_models.clone();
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
        match self.config_store.save_ai_provider(provider) {
            Ok(provider) => {
                self.config_info.state.settings.ai = provider;
                self.ai_settings
                    .key
                    .update(cx, |key, cx| key.set_value("", window, cx));
                self.ai_settings.feedback(true, "已保存 AI Provider。");
            }
            Err(err) => self.ai_settings.feedback(false, err.to_string()),
        }
        cx.notify();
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
            self.ai_settings.feedback(false, "请填写名称和内容。");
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
                self.select_asset(asset, (!delete).then_some(saved), window, cx);
                self.ai_settings.editing_asset = !delete;
                self.ai_settings.feedback(
                    true,
                    if delete {
                        "已删除条目"
                    } else {
                        "已保存条目"
                    },
                );
            }
            Err(err) => self.ai_settings.feedback(false, err.to_string()),
        }
        cx.notify();
    }
}

impl AiSettingsUi {
    fn feedback(&mut self, success: bool, message: impl Into<String>) {
        self.message = Some(Feedback {
            success,
            message: message.into(),
        });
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
            "删除条目？",
            Some(&title),
            &["取消", "删除"],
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
                    "模型服务",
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
            render_provider(form, info, &app, theme, cx)
        } else {
            render_assets(form, info, &app, theme, cx)
        })
        .children(form.message.as_ref().map(|message| {
            div()
                .flex()
                .items_start()
                .gap(px(6.0))
                .px(px(10.0))
                .py(px(7.0))
                .text_xs()
                .rounded(px(5.0))
                .bg(if message.success {
                    theme.success_soft
                } else {
                    theme.danger_soft
                })
                .text_color(if message.success {
                    theme.success_text()
                } else {
                    theme.error_text()
                })
                .child(
                    Icon::new(if message.success {
                        IconName::CircleCheck
                    } else {
                        IconName::CircleAlert
                    })
                    .size(px(14.0))
                    .flex_shrink_0(),
                )
                .child(div().min_w_0().flex_1().child(message.message.clone()))
        }))
        .into_any_element()
}

fn render_provider(
    form: &AiSettingsUi,
    info: &ConfigLoadResult,
    app: &WeakEntity<KunTerminalApp>,
    theme: &KunTheme,
    cx: &App,
) -> AnyElement {
    let active = &info.state.settings.ai;
    let changed = (active.mode == "openai") != form.mode_openai
        || active.openai_multi_modal != form.images
        || active.openai_base_url != form.base_url.read(cx).value().trim()
        || active.openai_model != form.model.read(cx).value().trim()
        || active.local_command != form.command.read(cx).value().trim()
        || !form.key.read(cx).value().trim().is_empty();
    let ready = if form.mode_openai {
        !form.model.read(cx).value().trim().is_empty()
    } else {
        !form.command.read(cx).value().trim().is_empty()
    };
    card(theme)
        .child(
            section_header("AI Provider", IconName::Bot, theme).child(
                div()
                    .text_size(px(11.0))
                    .text_color(theme.secondary_text())
                    .child(if active.mode == "openai" {
                        "当前使用 OpenAI"
                    } else {
                        "当前使用本地 CLI"
                    }),
            ),
        )
        .child(
            div().flex().items_center().gap(px(6.0)).children(
                [
                    ("本地 CLI", false, IconName::Terminal),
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
                }),
            ),
        )
        .when(form.mode_openai, |el| {
            el.child(field(
                "Base URL",
                Input::new(&form.base_url).aria_label("OpenAI Base URL"),
                theme,
            ))
            .child(field(
                "模型",
                Input::new(&form.model).aria_label("OpenAI 模型"),
                theme,
            ))
            .child(field(
                "API Key",
                Input::new(&form.key)
                    .content_type(InputContentType::Password)
                    .mask_toggle()
                    .aria_label("OpenAI API Key"),
                theme,
            ))
            .child(tab(
                "ai-images",
                "图片输入",
                IconName::Image,
                form.images,
                app,
                theme,
                |app, _, cx| {
                    app.ai_settings.images = !app.ai_settings.images;
                    cx.notify();
                },
            ))
        })
        .when(!form.mode_openai, |el| {
            el.child(field(
                "命令",
                Input::new(&form.command)
                    .font_family("monospace")
                    .aria_label("本地 CLI 命令"),
                theme,
            ))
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
                            .child("未保存"),
                    )
                })
                .child(action_button(
                    compact_button("save-provider", "保存")
                        .primary()
                        .icon(IconName::Save)
                        .disabled(!changed || !ready),
                    app,
                    |app, window, cx| app.save_ai_provider(window, cx),
                )),
        )
        .into_any_element()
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
                compact_button("ai-add-asset", "新建").icon(IconName::Plus),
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
                    .child("暂无条目"),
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
                            "编辑条目"
                        } else {
                            "新建条目"
                        },
                    ))
                    .child(field(
                        if kind == Asset::Memory {
                            "连接名称或 ID"
                        } else {
                            "名称"
                        },
                        Input::new(&form.name).aria_label(if kind == Asset::Memory {
                            "连接名称或 ID"
                        } else {
                            "名称"
                        }),
                        theme,
                    ))
                    .child(field("内容", Editor::new(&form.text).h(px(124.0)), theme))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap(px(5.0))
                            .when(form.entry_id.is_some(), |el| {
                                el.child(action_button(
                                    icon_button("delete-asset", IconName::Trash, "删除条目")
                                        .text_color(theme.error_text()),
                                    app,
                                    |app, window, cx| app.confirm_delete_ai_asset(window, cx),
                                ))
                            })
                            .child(action_button(
                                compact_button("cancel-asset", "取消").ghost(),
                                app,
                                |app, _, cx| {
                                    app.ai_settings.editing_asset = false;
                                    app.ai_settings.entry_id = None;
                                    app.ai_settings.message = None;
                                    cx.notify();
                                },
                            ))
                            .child(action_button(
                                compact_button("save-asset", "保存条目")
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
