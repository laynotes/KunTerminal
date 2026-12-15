use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button as NativeButton, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::{Disableable, Icon, Selectable, Sizable};
use gpui_kit::{
    Anchor, AnyElement, AppContext, Context, Entity, Focusable, FontWeight, SharedString,
    WeakEntity, Window, div, prelude::*, px,
};
use kun_core::ai::normalize_reasoning_effort;

use crate::app::KunTerminalApp;
use crate::app::ai_settings::{AiProviders, ProviderChoice};
use crate::brand::Brand;
use crate::i18n::tr;
use crate::theme::KunTheme;
use crate::views::controls::{Button, brand_icon, compact_button, enter_popover, icon_button};

use super::super::TerminalWorkspace;

const RAIL_WIDTH: f32 = 54.0;
const PANEL_MAX_WIDTH: f32 = 520.0;

#[derive(Clone, Debug, PartialEq, Eq)]
struct PickerModel {
    id: String,
    label: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PickerProvider {
    key: String,
    name: String,
    brand: Brand,
    provider_id: Option<String>,
    local_command: Option<String>,
    models: Vec<PickerModel>,
    selected_model: String,
    active: bool,
    supports_effort: bool,
}

impl PickerProvider {
    fn is_local(&self) -> bool {
        self.local_command.is_some()
    }
}

pub(super) struct ModelPicker {
    search: Entity<InputState>,
    effort: Entity<SliderState>,
    selected_provider: Option<String>,
    workspace: WeakEntity<TerminalWorkspace>,
}

fn picker_providers(catalog: &AiProviders) -> Vec<PickerProvider> {
    let mut providers = Vec::new();
    let using_openai = catalog.using_openai();
    let local_model = catalog.current.local_model.trim().to_owned();
    if let Some(command) = catalog.custom_command() {
        let mut models = Vec::new();
        if !local_model.is_empty() {
            models.push(PickerModel {
                id: local_model.clone(),
                label: local_model.clone(),
            });
        }
        providers.push(PickerProvider {
            key: format!("local:{command}"),
            name: tr("自定义命令").to_owned(),
            brand: Brand::from_command(command),
            provider_id: None,
            local_command: Some(command.to_owned()),
            models,
            selected_model: if using_openai {
                String::new()
            } else {
                local_model.clone()
            },
            active: !using_openai,
            supports_effort: false,
        });
    }
    let selected_local = catalog.selected_local().map(|option| option.command);
    for option in catalog.local.iter().filter(|option| option.path.is_some()) {
        let active = !using_openai
            && catalog.custom_command().is_none()
            && selected_local == Some(option.command);
        let mut models: Vec<PickerModel> = option
            .models
            .iter()
            .map(|model| PickerModel {
                id: model.id.clone(),
                label: model.label.clone(),
            })
            .collect();
        if active && !local_model.is_empty() && !models.iter().any(|model| model.id == local_model)
        {
            models.insert(
                0,
                PickerModel {
                    id: local_model.clone(),
                    label: local_model.clone(),
                },
            );
        }
        providers.push(PickerProvider {
            key: format!("local:{}", option.command),
            name: option.label.to_owned(),
            brand: Brand::from_command(option.command),
            provider_id: None,
            local_command: Some(option.command.to_owned()),
            models,
            selected_model: if active {
                local_model.clone()
            } else {
                String::new()
            },
            active,
            supports_effort: option.supports_effort,
        });
    }
    let active_api = catalog.active_api_id();
    for provider in catalog.api_providers() {
        let brand = Brand::from_provider(&provider.kind, &provider.name);
        let name = if provider.name.trim().is_empty() {
            tr(brand.label()).to_owned()
        } else {
            provider.name.clone()
        };
        let active = using_openai && active_api.as_deref() == Some(provider.id.as_str());
        let models = catalog
            .provider_models(&provider)
            .into_iter()
            .map(|id| PickerModel {
                label: id.clone(),
                id,
            })
            .collect();
        providers.push(PickerProvider {
            key: format!("api:{}", provider.id),
            name,
            brand,
            provider_id: Some(provider.id),
            local_command: None,
            models,
            selected_model: if active {
                catalog.current.openai_model.trim().to_owned()
            } else {
                String::new()
            },
            active,
            supports_effort: true,
        });
    }
    providers
}

fn search_results<'a>(
    providers: &'a [PickerProvider],
    query: &str,
) -> Vec<(&'a PickerProvider, Vec<&'a PickerModel>)> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return Vec::new();
    }
    let mut results = Vec::new();
    for provider in providers {
        let provider_matches = provider.name.to_lowercase().contains(&query);
        let models: Vec<_> = provider
            .models
            .iter()
            .filter(|model| {
                provider_matches
                    || model.id.to_lowercase().contains(&query)
                    || model.label.to_lowercase().contains(&query)
            })
            .collect();
        if !models.is_empty() {
            results.push((provider, models));
        }
    }
    results
}

fn effort_index(raw: &str) -> usize {
    match normalize_reasoning_effort(raw) {
        Some("low") => 0,
        Some("high") => 2,
        _ => 1,
    }
}

fn effort_label(raw: &str) -> &'static str {
    match normalize_reasoning_effort(raw) {
        Some("low") => tr("低"),
        Some("medium") => tr("中"),
        Some("high") => tr("高"),
        _ => tr("默认"),
    }
}

impl ModelPicker {
    pub(super) fn new(
        workspace: WeakEntity<TerminalWorkspace>,
        window: &mut Window,
        cx: &mut Context<TerminalWorkspace>,
    ) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx));
        crate::i18n::placeholder(&search, "搜索模型或提供商…", window, cx);
        cx.subscribe(&search, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        let effort = cx.new(|_| {
            SliderState::new()
                .min(0.0)
                .max(2.0)
                .step(1.0)
                .default_value(1.0)
        });
        cx.subscribe(
            &effort,
            |workspace, _, event: &SliderEvent, cx| match event {
                SliderEvent::Change(_) => cx.notify(),
                SliderEvent::Release(value) => {
                    let index = value.end().round().clamp(0.0, 2.0) as usize;
                    let level = ["low", "medium", "high"][index];
                    let app = workspace.app.clone();
                    let _ = app.update(cx, |app, cx| app.set_reasoning_effort(level, cx));
                    cx.notify();
                }
            },
        )
        .detach();
        Self {
            search,
            effort,
            selected_provider: None,
            workspace,
        }
    }

    pub(super) fn render(
        &self,
        app: &WeakEntity<KunTerminalApp>,
        theme: &KunTheme,
        working: bool,
        cx: &mut Context<TerminalWorkspace>,
    ) -> AnyElement {
        let (label, brand, saving) = {
            let catalog = cx.global::<AiProviders>();
            (catalog.label(), catalog.active_brand(), catalog.saving)
        };
        let trigger = compact_button("ai-provider", label)
            .w_full()
            .icon(brand)
            .dropdown_caret(true)
            .tooltip(tr("切换模型或本地 CLI"))
            .disabled(working || saving)
            .loading(saving);
        if working {
            return div()
                .w_full()
                .max_w(px(158.0))
                .min_w_0()
                .child(trigger)
                .into_any_element();
        }
        let search = self.search.clone();
        let reset_search = search.clone();
        let focus = search.read(cx).focus_handle(cx);
        let effort = self.effort.clone();
        let open_effort = effort.clone();
        let workspace = self.workspace.clone();
        let open_workspace = workspace.clone();
        let app = app.clone();
        let theme = theme.clone();
        let locked = working;

        let popover = Popover::new("ai-model-picker")
            .appearance(false)
            .anchor(Anchor::BottomRight)
            .offset(px(8.0))
            .w_full()
            .min_w_0()
            .track_focus(&focus)
            .trigger(trigger)
            .on_open_change(move |open, window, cx| {
                if !open {
                    reset_search.update(cx, |input, cx| input.set_value("", window, cx));
                    return;
                }
                reset_search.update(cx, |input, cx| input.set_value("", window, cx));
                let (effort_position, active_key) = {
                    let catalog = cx.global::<AiProviders>();
                    let providers = picker_providers(catalog);
                    let active_key = providers
                        .iter()
                        .find(|provider| provider.active)
                        .or_else(|| providers.first())
                        .map(|provider| provider.key.clone());
                    (effort_index(&catalog.current.reasoning_effort), active_key)
                };
                open_effort.update(cx, |state, cx| {
                    state.set_value(effort_position as f32, window, cx)
                });
                let _ = open_workspace.update(cx, |workspace, cx| {
                    workspace.copilot.model_picker.selected_provider = active_key;
                    cx.notify();
                });
            })
            .content(move |_, window, cx| {
                let catalog = cx.global::<AiProviders>();
                let providers = picker_providers(catalog);
                let query = search.read(cx).value().trim().to_lowercase();
                let current_effort = catalog.current.reasoning_effort.clone();
                let fetch_error = catalog.fetch_error.clone();
                let fetching = catalog.fetching_models;
                let scanning = catalog.scanning;
                let saving = catalog.saving;
                let popover = cx.weak_entity();
                let theme = &theme;
                let viewport = window.viewport_size();
                let panel_width = px(PANEL_MAX_WIDTH).min(viewport.width - px(24.0));
                let list_height = (viewport.height - px(160.0)).clamp(px(200.0), px(400.0));
                let selected_key = {
                    let picker = workspace
                        .read_with(cx, |workspace, _| {
                            workspace.copilot.model_picker.selected_provider.clone()
                        })
                        .ok()
                        .flatten();
                    picker
                };
                let selected_provider = selected_key
                    .as_deref()
                    .and_then(|key| providers.iter().find(|provider| provider.key == key))
                    .or_else(|| providers.iter().find(|provider| provider.active))
                    .or_else(|| providers.first());
                let refreshing = fetching
                    || selected_provider.is_some_and(|provider| provider.is_local()) && scanning;
                let effort_enabled =
                    selected_provider.is_some_and(|provider| provider.supports_effort);

                let mut rail = div()
                    .id("ai-provider-rail")
                    .w(px(RAIL_WIDTH))
                    .flex_shrink_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(3.0))
                    .py(px(8.0))
                    .bg(theme.canvas)
                    .border_r_1()
                    .border_color(theme.line_soft)
                    .overflow_y_scroll();
                for provider in &providers {
                    let selected =
                        selected_provider.is_some_and(|current| current.key == provider.key);
                    let key = provider.key.clone();
                    let workspace = workspace.clone();
                    let search = search.clone();
                    let icon = brand_icon(provider.brand, px(19.0), theme);
                    rail = rail.child(
                        Button::new(
                            NativeButton::new(SharedString::from(format!(
                                "ai-provider-tab-{}",
                                provider.key
                            )))
                            .xsmall()
                            .w(px(36.0))
                            .h(px(38.0))
                            .rounded(px(8.0))
                            .accessibility_label(provider.name.clone()),
                        )
                        .ghost()
                        .selected(selected)
                        .when(selected, |el| el.bg(theme.surface_hover))
                        .tooltip(provider.name.clone())
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .items_center()
                                .justify_center()
                                .gap(px(2.0))
                                .child(icon)
                                .child(div().size(px(4.0)).rounded_full().bg(if provider.active {
                                    theme.primary
                                } else {
                                    gpui_kit::transparent_black()
                                })),
                        )
                        .on_click(move |_, window, cx| {
                            search.update(cx, |input, cx| input.set_value("", window, cx));
                            let _ = workspace.update(cx, |workspace, cx| {
                                workspace.copilot.model_picker.selected_provider =
                                    Some(key.clone());
                                cx.notify();
                            });
                        }),
                    );
                }

                let mut list = div()
                    .id("ai-model-list")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(px(5.0));

                let mut header: Option<AnyElement> = None;
                if query.is_empty() {
                    if let Some(provider) = selected_provider {
                        header = Some(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .px(px(10.0))
                                .pt(px(8.0))
                                .pb(px(4.0))
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.secondary_text())
                                .child(provider.name.clone())
                                .child(format!(
                                    "{} {}",
                                    provider.models.len() + usize::from(provider.is_local()),
                                    tr("个模型")
                                ))
                                .into_any_element(),
                        );
                        if let Some(command) = provider.local_command.as_ref() {
                            let selected = provider.active && provider.selected_model.is_empty();
                            list = list.child(model_row(
                                SharedString::from(format!("ai-model-default-{}", provider.key)),
                                tr("默认模型（沿用 CLI 配置）"),
                                selected,
                                theme,
                                {
                                    let popover = popover.clone();
                                    let app = app.clone();
                                    let command = command.clone();
                                    move |window, cx| {
                                        if locked {
                                            return;
                                        }
                                        let _ = popover
                                            .update(cx, |popover, cx| popover.dismiss(window, cx));
                                        let _ = app.update(cx, |app, cx| {
                                            app.select_provider(
                                                ProviderChoice::local_model(command.clone(), ""),
                                                window,
                                                cx,
                                            )
                                        });
                                    }
                                },
                            ));
                            if provider.models.is_empty() {
                                list = list.child(empty_hint(theme, tr("该 CLI 使用默认模型")));
                                list = list.child(empty_hint(
                                    theme,
                                    tr("未发现可切换的模型，可沿用 CLI 配置"),
                                ));
                            }
                        }
                        for model in &provider.models {
                            let selected = provider.active && provider.selected_model == model.id;
                            let id = SharedString::from(format!(
                                "ai-model-{}-{}",
                                provider.key, model.id
                            ));
                            let m = model.clone();
                            let provider_id = provider.provider_id.clone();
                            let command = provider.local_command.clone();
                            list =
                                list.child(model_row(id, model.label.clone(), selected, theme, {
                                    let popover = popover.clone();
                                    let app = app.clone();
                                    move |window, cx| {
                                        if locked {
                                            return;
                                        }
                                        let _ = popover
                                            .update(cx, |popover, cx| popover.dismiss(window, cx));
                                        let choice = if let Some(command) = &command {
                                            ProviderChoice::local_model(
                                                command.clone(),
                                                m.id.clone(),
                                            )
                                        } else {
                                            ProviderChoice::api(
                                                provider_id.clone().unwrap_or_default(),
                                                m.id.clone(),
                                            )
                                        };
                                        let _ = app.update(cx, |app, cx| {
                                            app.select_provider(choice, window, cx)
                                        });
                                    }
                                }));
                        }
                        if provider.models.is_empty() && !provider.is_local() {
                            list = list.child(
                                empty_state(theme, tr("暂无可用模型")).child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(theme.secondary_text())
                                        .child(tr("请在 AI 设置中配置提供商并拉取模型")),
                                ),
                            );
                        }
                    } else {
                        list = list.child(empty_state(theme, tr("暂无可用模型")));
                    }
                } else {
                    let results = search_results(&providers, &query);
                    header = Some(
                        div()
                            .px(px(10.0))
                            .pt(px(8.0))
                            .pb(px(4.0))
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.secondary_text())
                            .child(tr("搜索结果"))
                            .into_any_element(),
                    );
                    if results.is_empty() {
                        list = list.child(empty_state(theme, tr("没有匹配的模型")));
                    }
                    for (provider, models) in results {
                        list = list.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .px(px(8.0))
                                .pt(px(6.0))
                                .pb(px(2.0))
                                .child(brand_icon(provider.brand, px(12.0), theme))
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.secondary_text())
                                        .child(provider.name.clone()),
                                ),
                        );
                        for model in models {
                            let selected = provider.active && provider.selected_model == model.id;
                            let id = SharedString::from(format!(
                                "ai-search-model-{}-{}",
                                provider.key, model.id
                            ));
                            let m = model.clone();
                            let provider_id = provider.provider_id.clone();
                            let command = provider.local_command.clone();
                            list =
                                list.child(model_row(id, model.label.clone(), selected, theme, {
                                    let popover = popover.clone();
                                    let app = app.clone();
                                    move |window, cx| {
                                        if locked {
                                            return;
                                        }
                                        let _ = popover
                                            .update(cx, |popover, cx| popover.dismiss(window, cx));
                                        let choice = if let Some(command) = &command {
                                            ProviderChoice::local_model(
                                                command.clone(),
                                                m.id.clone(),
                                            )
                                        } else {
                                            ProviderChoice::api(
                                                provider_id.clone().unwrap_or_default(),
                                                m.id.clone(),
                                            )
                                        };
                                        let _ = app.update(cx, |app, cx| {
                                            app.select_provider(choice, window, cx)
                                        });
                                    }
                                }));
                        }
                    }
                }

                let mut top = div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .px(px(8.0))
                    .py(px(8.0))
                    .border_b_1()
                    .border_color(theme.line_soft)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_1()
                            .min_w_0()
                            .h(px(32.0))
                            .rounded(px(6.0))
                            .border_1()
                            .border_color(theme.line)
                            .bg(theme.canvas)
                            .child(
                                div().pl(px(8.0)).pr(px(4.0)).child(
                                    Icon::new(IconName::Search)
                                        .size(px(14.0))
                                        .text_color(theme.secondary_text()),
                                ),
                            )
                            .child(
                                div().flex_1().min_w_0().child(
                                    Input::new(&search)
                                        .small()
                                        .appearance(false)
                                        .aria_label(tr("搜索模型或提供商"))
                                        .text_size(px(12.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.text),
                                ),
                            ),
                    );
                let refresh_brand = app.clone();
                let refresh_target = selected_provider.and_then(|provider| {
                    if provider.is_local() {
                        None
                    } else {
                        provider.provider_id.clone()
                    }
                });
                let refresh_is_api = selected_provider.is_some_and(|provider| !provider.is_local());
                top = top.child(
                    icon_button("ai-models-refresh", IconName::RefreshCw, tr("刷新模型"))
                        .loading(refreshing)
                        .disabled(saving || refreshing)
                        .on_click(move |_, window, cx| {
                            if refresh_is_api {
                                let target = refresh_target.clone();
                                let _ = refresh_brand
                                    .update(cx, |app, cx| app.refresh_models(target, window, cx));
                            } else {
                                AiProviders::refresh(cx);
                            }
                        }),
                );
                let settings_app = app.clone();
                let settings_popover = popover.clone();
                top = top.child(
                    icon_button("ai-models-settings", IconName::Settings, tr("打开 AI 设置"))
                        .on_click(move |_, window, cx| {
                            let _ = settings_popover
                                .update(cx, |popover, cx| popover.dismiss(window, cx));
                            let _ =
                                settings_app.update(cx, |app, cx| app.open_ai_settings(window, cx));
                        }),
                );

                let mut panel = div()
                    .id("ai-model-picker-panel")
                    .w(panel_width)
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .rounded(px(10.0))
                    .bg(theme.surface)
                    .text_color(theme.text)
                    .border_1()
                    .border_color(theme.line)
                    .shadow_lg()
                    .child(top);
                if let Some(error) = fetch_error {
                    panel = panel.child(
                        div()
                            .px(px(12.0))
                            .py(px(5.0))
                            .text_xs()
                            .text_color(theme.error_text())
                            .border_b_1()
                            .border_color(theme.line_soft)
                            .child(crate::i18n::error(&error)),
                    );
                }
                let body = div().flex().h(list_height).min_h_0().child(rail).child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .children(header)
                        .child(list),
                );
                panel = panel.child(body);
                let position = effort.read(cx).value().end().round().clamp(0.0, 2.0) as usize;
                let level = if position == effort_index(&current_effort) {
                    effort_label(&current_effort)
                } else {
                    match position {
                        0 => tr("低"),
                        2 => tr("高"),
                        _ => tr("中"),
                    }
                };
                let effort_text = format!("{} · {level}", tr("推理强度"));
                panel = panel.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .px(px(12.0))
                        .py(px(8.0))
                        .border_t_1()
                        .border_color(theme.line_soft)
                        .child(
                            Icon::new(IconName::Minus)
                                .size(px(14.0))
                                .text_color(theme.secondary_text()),
                        )
                        .child(
                            div().flex_1().min_w_0().child(
                                Slider::new(&effort)
                                    .disabled(!effort_enabled)
                                    .accessibility_label(tr("推理强度")),
                            ),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_xs()
                                .text_color(theme.secondary_text())
                                .child(effort_text),
                        ),
                );
                enter_popover(panel, "ai-model-picker-enter", cx)
            });
        div()
            .w_full()
            .max_w(px(158.0))
            .min_w_0()
            .child(popover)
            .into_any_element()
    }
}

fn model_row(
    id: SharedString,
    label: impl Into<SharedString>,
    selected: bool,
    theme: &KunTheme,
    on_click: impl Fn(&mut Window, &mut gpui_kit::App) + 'static,
) -> AnyElement {
    let label = label.into();
    Button::new(
        NativeButton::new(id)
            .xsmall()
            .w_full()
            .h(px(34.0))
            .px(px(10.0))
            .rounded(px(6.0))
            .font_weight(if selected {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::MEDIUM
            })
            .accessibility_label(label.clone()),
    )
    .ghost()
    .selected(selected)
    .when(selected, |el| {
        el.bg(theme.surface_hover).text_color(theme.text)
    })
    .child(
        div()
            .flex()
            .items_center()
            .w_full()
            .min_w_0()
            .justify_between()
            .gap(px(8.0))
            .child(div().min_w_0().truncate().child(label))
            .when(selected, |el| {
                el.child(
                    Icon::new(IconName::Check)
                        .size(px(14.0))
                        .text_color(theme.text),
                )
            }),
    )
    .on_click(move |_, window, cx| on_click(window, cx))
    .into_any_element()
}

fn empty_state(theme: &KunTheme, text: &'static str) -> gpui_kit::Div {
    div()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(4.0))
        .px(px(12.0))
        .py(px(36.0))
        .text_size(px(12.0))
        .text_color(theme.secondary_text())
        .child(text)
}

fn empty_hint(theme: &KunTheme, text: &'static str) -> gpui_kit::Div {
    div()
        .px(px(10.0))
        .py(px(6.0))
        .text_xs()
        .text_color(theme.secondary_text())
        .child(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kun_core::ai::LocalCliModel;
    use kun_proto::AiApiProvider;

    fn local_option(command: &'static str, label: &'static str) -> kun_core::ai::LocalCliOption {
        kun_core::ai::LocalCliOption {
            label,
            command,
            path: Some("bin/tool".into()),
            models: vec![LocalCliModel {
                id: "model-a".into(),
                label: "Model A".into(),
            }],
            supports_effort: command == "codex",
        }
    }

    #[test]
    fn built_picker_lists_local_cli_and_api_providers_with_models() {
        let mut catalog = AiProviders::default();
        catalog.current.mode = "local".into();
        catalog.current.local_command = "codex".into();
        catalog.current.local_model = "gpt-5.4".into();
        catalog.local = vec![
            local_option("codex", "Codex"),
            local_option("gemini", "Gemini"),
        ];
        catalog.current.providers = vec![AiApiProvider {
            id: "p-ds".into(),
            name: "DeepSeek".into(),
            kind: "deepseek".into(),
            base_url: "https://api.deepseek.com".into(),
            api_key: String::new(),
            models: vec!["deepseek-chat".into()],
            multi_modal: false,
        }];
        let providers = picker_providers(&catalog);
        assert_eq!(providers.len(), 3);
        let codex = providers.iter().find(|p| p.key == "local:codex").unwrap();
        assert!(codex.active);
        assert_eq!(codex.selected_model, "gpt-5.4");
        assert_eq!(codex.brand, Brand::OpenAi);
        assert!(codex.supports_effort);
        let gemini = providers.iter().find(|p| p.key == "local:gemini").unwrap();
        assert!(!gemini.active);
        assert_eq!(gemini.brand, Brand::Gemini);
        assert!(!gemini.supports_effort);
        let deepseek = providers.iter().find(|p| p.key == "api:p-ds").unwrap();
        assert!(!deepseek.active);
        assert_eq!(deepseek.brand, Brand::DeepSeek);
        assert_eq!(deepseek.models[0].id, "deepseek-chat");
    }

    #[test]
    fn search_matches_model_names_and_provider_names() {
        let mut catalog = AiProviders::default();
        catalog.current.mode = "openai".into();
        catalog.current.active_provider_id = "p-openai".into();
        catalog.current.openai_model = "gpt-4o".into();
        catalog.current.providers = vec![
            AiApiProvider {
                id: "p-openai".into(),
                name: "OpenAI".into(),
                kind: "openai".into(),
                base_url: "https://api.openai.com".into(),
                api_key: String::new(),
                models: vec!["gpt-4o".into(), "o4-mini".into()],
                multi_modal: true,
            },
            AiApiProvider {
                id: "p-ds".into(),
                name: "DeepSeek".into(),
                kind: "deepseek".into(),
                base_url: "https://api.deepseek.com".into(),
                api_key: String::new(),
                models: vec!["deepseek-chat".into()],
                multi_modal: false,
            },
        ];
        let providers = picker_providers(&catalog);
        let results = search_results(&providers, "mini");
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].0.key, "api:p-openai");
        assert_eq!(results[0].1[0].id, "o4-mini");
        let results = search_results(&providers, "deepseek");
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].1.len(), 1);
        let results = search_results(&providers, "openai");
        assert_eq!(results[0].1.len(), 2);
        assert!(search_results(&providers, "missing").is_empty());
    }
}
