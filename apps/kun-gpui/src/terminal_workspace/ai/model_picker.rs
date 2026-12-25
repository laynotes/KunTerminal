use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button as NativeButton, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{Disableable, Icon, Selectable, Sizable};
use gpui_kit::{
    Anchor, AnyElement, AppContext, Context, Entity, Focusable, FontWeight, SharedString,
    WeakEntity, Window, div, prelude::*, px,
};
use kun_core::ai::normalize_reasoning_effort;

use crate::app::KunTerminalApp;
use crate::app::ai_settings::{
    AiProviders, ProviderChoice, local_model_display_name, strip_legacy_agy_effort_suffix,
};
use crate::brand::Brand;
use crate::i18n::tr;
use crate::theme::KunTheme;
use crate::views::controls::{
    Button, enter_popover_above, icon_button, provider_mark, small_icon_button,
};

use super::AiPanel;

const RAIL_WIDTH: f32 = 52.0;
const BODY_HEIGHT: f32 = 280.0;

#[derive(Clone, Debug, PartialEq, Eq)]
struct PickerModel {
    id: String,
    label: String,
    effort_levels: Option<Vec<String>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PickerProvider {
    key: String,
    name: String,
    brand: Brand,
    provider_id: Option<String>,
    local_command: Option<String>,
    default_model: Option<String>,
    default_effort: Option<String>,
    models: Vec<PickerModel>,
    effort_levels: Vec<String>,
    selected_model: String,
    active: bool,
    supports_effort: bool,
}

impl PickerProvider {
    fn is_local(&self) -> bool {
        self.local_command.is_some()
    }

    fn effective_effort_levels(&self) -> Vec<String> {
        if !self.supports_effort {
            return Vec::new();
        }
        let effective_model = if self.active && !self.selected_model.trim().is_empty() {
            self.selected_model.trim()
        } else {
            self.default_model.as_deref().unwrap_or_default().trim()
        };
        if !effective_model.is_empty()
            && let Some(model) = self.models.iter().find(|model| model.id == effective_model)
            && let Some(levels) = &model.effort_levels
        {
            return levels.clone();
        }
        if self.local_command.as_deref() == Some("agy") && effective_model.is_empty() {
            return Vec::new();
        }
        self.effort_levels.clone()
    }
}

pub(super) struct ModelPicker {
    search: Entity<InputState>,
    selected_provider: Option<String>,
    workspace: WeakEntity<AiPanel>,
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
                effort_levels: None,
            });
        }
        providers.push(PickerProvider {
            key: format!("local:{command}"),
            name: tr("自定义命令").to_owned(),
            brand: Brand::from_command(command),
            provider_id: None,
            local_command: Some(command.to_owned()),
            default_model: None,
            default_effort: None,
            models,
            effort_levels: Vec::new(),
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
                effort_levels: model.effort_levels.clone(),
            })
            .collect();
        let normalized_local_model = if option.command == "agy" {
            let stripped = strip_legacy_agy_effort_suffix(&local_model);
            if models.iter().any(|model| model.id == stripped) {
                stripped.to_owned()
            } else {
                local_model.clone()
            }
        } else {
            local_model.clone()
        };
        if active
            && !normalized_local_model.is_empty()
            && !models
                .iter()
                .any(|model| model.id == normalized_local_model)
        {
            models.insert(
                0,
                PickerModel {
                    id: normalized_local_model.clone(),
                    label: normalized_local_model.clone(),
                    effort_levels: None,
                },
            );
        }
        let effort_levels = if option.supports_effort && option.effort_levels.is_empty() {
            ["low", "medium", "high"]
                .into_iter()
                .map(str::to_owned)
                .collect()
        } else {
            option.effort_levels.clone()
        };
        providers.push(PickerProvider {
            key: format!("local:{}", option.command),
            name: option.label.to_owned(),
            brand: Brand::from_command(option.command),
            provider_id: None,
            local_command: Some(option.command.to_owned()),
            default_model: option.default_model.clone(),
            default_effort: option.default_effort.clone(),
            models,
            effort_levels,
            selected_model: if active {
                normalized_local_model
            } else {
                String::new()
            },
            active,
            supports_effort: option.supports_effort,
        });
    }
    let include_api = !catalog.current.providers.is_empty()
        || catalog.has_configured_api()
        || providers.is_empty();
    if include_api {
        let active_api = catalog.active_api_id();
        for provider in catalog.api_providers() {
            let brand = Brand::from_api_provider(
                &provider.kind,
                &provider.name,
                &provider.base_url,
                &provider.models,
            );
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
                    effort_levels: None,
                })
                .collect();
            providers.push(PickerProvider {
                key: format!("api:{}", provider.id),
                name,
                brand,
                provider_id: Some(provider.id),
                local_command: None,
                default_model: None,
                default_effort: None,
                models,
                effort_levels: ["low", "medium", "high"]
                    .into_iter()
                    .map(str::to_owned)
                    .collect(),
                selected_model: if active {
                    catalog.current.openai_model.trim().to_owned()
                } else {
                    String::new()
                },
                active,
                supports_effort: true,
            });
        }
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

fn effort_short_label(level: &str) -> &'static str {
    match normalize_reasoning_effort(level) {
        Some("low") => tr("低"),
        Some("medium") => tr("中"),
        Some("high") => tr("高"),
        Some("xhigh") => tr("极高"),
        Some("max") => tr("最大"),
        _ => tr("默认"),
    }
}

fn clamp_effort_level(raw: &str, allowed: &[String]) -> String {
    const ORDER: &[&str] = &["low", "medium", "high", "xhigh", "max"];
    if raw.is_empty() || allowed.is_empty() {
        return String::new();
    }
    if allowed.iter().any(|level| level == raw) {
        return raw.to_owned();
    }
    let rank = |level: &str| ORDER.iter().position(|&k| k == level).unwrap_or(usize::MAX);
    let req_rank = rank(raw);
    if let Some(best) = allowed
        .iter()
        .filter(|level| rank(level) <= req_rank)
        .max_by_key(|level| rank(level))
    {
        return best.clone();
    }
    allowed
        .iter()
        .min_by_key(|level| rank(level))
        .cloned()
        .unwrap_or_default()
}

fn trigger_tooltip(catalog: &AiProviders) -> String {
    if catalog.using_openai() {
        let model = catalog.current.openai_model.trim();
        if let Some(provider) = catalog.active_api() {
            let name = if provider.name.trim().is_empty() {
                tr(Brand::from_api_provider(
                    &provider.kind,
                    &provider.name,
                    &provider.base_url,
                    &provider.models,
                )
                .label())
                .to_owned()
            } else {
                provider.name
            };
            if !model.is_empty() {
                return format!("{name} · {model}");
            }
            return name;
        }
    } else if let Some(option) = catalog.selected_local() {
        let model = catalog.current.local_model.trim();
        if !model.is_empty() {
            let display = local_model_display_name(option, model);
            return format!("{} · {display}", option.label);
        }
        if let Some(def) = &option.default_model {
            let display = local_model_display_name(option, def);
            return format!("{} · {} ({display})", option.label, tr("默认"));
        }
        return format!("{} · {}", option.label, tr("本地 CLI"));
    }
    tr("切换模型或本地 CLI").to_owned()
}

fn select_model_handler(
    locked: bool,
    popover: WeakEntity<gpui_kit::component::popover::PopoverState>,
    app: WeakEntity<KunTerminalApp>,
    command: Option<String>,
    provider_id: Option<String>,
    model_id: String,
) -> impl Fn(&mut Window, &mut gpui_kit::App) + 'static {
    move |window, cx| {
        if locked {
            return;
        }
        let _ = popover.update(cx, |popover, cx| popover.dismiss(window, cx));
        let choice = if let Some(command) = &command {
            ProviderChoice::local_model(command.clone(), model_id.clone())
        } else {
            ProviderChoice::api(provider_id.clone().unwrap_or_default(), model_id.clone())
        };
        let _ = app.update(cx, |app, cx| app.select_provider(choice, window, cx));
    }
}

impl ModelPicker {
    pub(super) fn new(
        workspace: WeakEntity<AiPanel>,
        window: &mut Window,
        cx: &mut Context<AiPanel>,
    ) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx));
        crate::i18n::placeholder(&search, "搜索模型或提供商…", window, cx);
        cx.subscribe(&search, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        Self {
            search,
            selected_provider: None,
            workspace,
        }
    }

    pub(super) fn render(
        &self,
        app: &WeakEntity<KunTerminalApp>,
        theme: &KunTheme,
        working: bool,
        drawer_width: f32,
        cx: &mut Context<AiPanel>,
    ) -> AnyElement {
        let (label, effort_badge, brand, provider_name, saving, tooltip) = {
            let catalog = cx.global::<AiProviders>();
            let effort = normalize_reasoning_effort(&catalog.current.reasoning_effort)
                .filter(|_| catalog.supports_effort())
                .map(effort_short_label);
            (
                catalog.label(),
                effort,
                catalog.active_brand(),
                catalog.active_provider_name(),
                catalog.saving,
                trigger_tooltip(catalog),
            )
        };
        let trigger = Button::new(
            NativeButton::new("ai-provider")
                .xsmall()
                .h(px(28.0))
                .px(px(7.0))
                .rounded(px(8.0))
                .font_weight(FontWeight::MEDIUM)
                .accessibility_label(label.clone()),
        )
        .ghost()
        .dropdown_caret(true)
        .tooltip(tooltip)
        .disabled(working || saving)
        .loading(saving)
        .child(
            div()
                .flex()
                .items_center()
                .min_w_0()
                .max_w(px((drawer_width - 216.0).clamp(88.0, 210.0)))
                .gap(px(5.0))
                .when(!saving, |el| {
                    let size = if brand == Brand::Custom {
                        px(16.0)
                    } else {
                        px(14.0)
                    };
                    el.child(provider_mark(brand, &provider_name, size, theme))
                })
                .child(div().min_w_0().truncate().child(label))
                .when_some(effort_badge, |el, eff| {
                    el.child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(11.0))
                            .text_color(theme.secondary_text())
                            .child(eff),
                    )
                }),
        );
        if working {
            return div()
                .min_w_0()
                .child(trigger)
                .into_any_element();
        }
        let search = self.search.clone();
        let reset_search = search.clone();
        let focus = search.read(cx).focus_handle(cx);
        let workspace = self.workspace.clone();
        let open_workspace = workspace.clone();
        let app = app.clone();
        let theme = theme.clone();
        let locked = working;
        let trigger_style = {
            let mut s = div().min_w_0();
            s.style().clone()
        };

        let popover = Popover::new("ai-model-picker")
            .appearance(false)
            .anchor(Anchor::BottomRight)
            .offset(px(6.0))
            .trigger_style(trigger_style)
            .track_focus(&focus)
            .trigger(trigger)
            .on_open_change(move |open, window, cx| {
                if !open {
                    reset_search.update(cx, |input, cx| input.set_value("", window, cx));
                    return;
                }
                // Full model lists are discovered lazily when the picker opens,
                // never while the app is merely starting up.
                AiProviders::ensure_local_models(cx);
                reset_search.update(cx, |input, cx| input.set_value("", window, cx));
                let active_key = {
                    let catalog = cx.global::<AiProviders>();
                    let providers = picker_providers(catalog);
                    providers
                        .iter()
                        .find(|provider| provider.active)
                        .or_else(|| providers.first())
                        .map(|provider| provider.key.clone())
                };
                let _ = open_workspace.update(cx, |workspace, cx| {
                    workspace.copilot.model_picker.selected_provider = active_key;
                    cx.notify();
                });
            })
            .content(move |_, window, cx| {
                let catalog = cx.global::<AiProviders>();
                let providers = picker_providers(catalog);
                let query = search.read(cx).value().trim().to_lowercase();
                let current_effort = normalize_reasoning_effort(&catalog.current.reasoning_effort)
                    .unwrap_or_default()
                    .to_owned();
                let fetch_error = catalog.fetch_error.clone();
                let fetching = catalog.fetching_models;
                let scanning = catalog.scanning;
                let saving = catalog.saving;
                let popover = cx.weak_entity();
                let theme = &theme;
                let viewport = window.viewport_size();
                let panel_width = px((drawer_width - 24.0).clamp(276.0, 560.0))
                    .min(viewport.width - px(24.0));
                let selected_key = workspace
                    .read_with(cx, |workspace, _| {
                        workspace.copilot.model_picker.selected_provider.clone()
                    })
                    .ok()
                    .flatten();
                let selected_provider = selected_key
                    .as_deref()
                    .and_then(|key| providers.iter().find(|provider| provider.key == key))
                    .or_else(|| providers.iter().find(|provider| provider.active))
                    .or_else(|| providers.first());
                let refreshing = fetching
                    || selected_provider.is_some_and(|provider| provider.is_local()) && scanning;
                let effective_levels = selected_provider
                    .map(PickerProvider::effective_effort_levels)
                    .unwrap_or_default();
                let effort_enabled = !effective_levels.is_empty();

                let local_providers: Vec<_> = providers.iter().filter(|p| p.is_local()).collect();
                let api_providers: Vec<_> = providers.iter().filter(|p| !p.is_local()).collect();
                let has_local = !local_providers.is_empty();
                let has_api = !api_providers.is_empty();
                let show_group_labels = has_local && has_api;

                let results = if query.is_empty() {
                    Vec::new()
                } else {
                    search_results(&providers, &query)
                };
                let list_height = px(BODY_HEIGHT).min((viewport.height - px(200.0)).max(px(180.0)));

                let mut rail = div()
                    .id("ai-provider-rail")
                    .w(px(RAIL_WIDTH))
                    .flex_shrink_0()
                    .h_full()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(4.0))
                    .py(px(8.0))
                    .bg(theme.canvas)
                    .border_r_1()
                    .border_color(theme.line_soft)
                    .overflow_y_scroll();

                if show_group_labels {
                    rail = rail.child(rail_group_label("CLI", theme));
                }
                for provider in &local_providers {
                    rail = rail.child(render_rail_item(
                        provider,
                        selected_provider.is_some_and(|current| current.key == provider.key),
                        &workspace,
                        &search,
                        theme,
                    ));
                }
                if show_group_labels {
                    rail = rail
                        .child(div().w(px(24.0)).h(px(1.0)).my(px(2.0)).bg(theme.line_soft))
                        .child(rail_group_label("API", theme));
                }
                for provider in &api_providers {
                    rail = rail.child(render_rail_item(
                        provider,
                        selected_provider.is_some_and(|current| current.key == provider.key),
                        &workspace,
                        &search,
                        theme,
                    ));
                }

                let mut list = div()
                    .id("ai-model-list")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .gap(px(2.0))
                    .p(px(6.0));

                let mut header: Option<AnyElement> = None;
                if query.is_empty() {
                    if let Some(provider) = selected_provider {
                        header = Some(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(8.0))
                                .px(px(10.0))
                                .pt(px(8.0))
                                .pb(px(4.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .min_w_0()
                                        .child(provider_mark(
                                            provider.brand,
                                            &provider.name,
                                            if provider.brand == Brand::Custom {
                                                px(16.0)
                                            } else {
                                                px(14.0)
                                            },
                                            theme,
                                        ))
                                        .child(
                                            div()
                                                .truncate()
                                                .text_xs()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme.text)
                                                .child(provider.name.clone()),
                                        )
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .px(px(5.0))
                                                .py(px(1.0))
                                                .rounded(px(4.0))
                                                .bg(theme.canvas)
                                                .border_1()
                                                .border_color(theme.line_soft)
                                                .text_size(px(10.0))
                                                .text_color(theme.secondary_text())
                                                .child(if provider.is_local() {
                                                    "CLI"
                                                } else {
                                                    "API"
                                                }),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .text_size(px(11.0))
                                        .text_color(theme.secondary_text())
                                        .child(format!(
                                            "{} {}",
                                            provider.models.len(),
                                            tr("个模型")
                                        )),
                                )
                                .into_any_element(),
                        );
                        if let Some(command) = provider.local_command.as_ref() {
                            let selected = provider.active && provider.selected_model.is_empty();
                            let (default_label, default_badge) =
                                match provider.default_model.as_deref() {
                                    Some(def) => {
                                        let display = provider
                                            .models
                                            .iter()
                                            .find(|model| model.id == def)
                                            .or_else(|| {
                                                (command == "agy").then(|| {
                                                    let base = strip_legacy_agy_effort_suffix(def);
                                                    provider
                                                        .models
                                                        .iter()
                                                        .find(|model| model.id == base)
                                                })?
                                            })
                                            .map(|model| model.label.trim())
                                            .filter(|label| !label.is_empty())
                                            .unwrap_or(def);
                                        (tr("沿用 CLI 默认"), Some(display.to_owned()))
                                    }
                                    None => (tr("默认模型（沿用 CLI 配置）"), None),
                                };
                            list = list.child(model_row(
                                SharedString::from(format!("ai-model-default-{}", provider.key)),
                                default_label,
                                default_badge,
                                selected,
                                theme,
                                select_model_handler(
                                    locked,
                                    popover.clone(),
                                    app.clone(),
                                    Some(command.clone()),
                                    None,
                                    String::new(),
                                ),
                            ));
                            if !provider.models.is_empty() {
                                list = list.child(
                                    div()
                                        .h(px(1.0))
                                        .flex_shrink_0()
                                        .mx(px(6.0))
                                        .my(px(3.0))
                                        .bg(theme.line_soft),
                                );
                            } else {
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
                            let badge = (provider.default_model.as_deref()
                                == Some(model.id.as_str()))
                            .then(|| tr("默认").to_owned());
                            list = list.child(model_row(
                                id,
                                model.label.clone(),
                                badge,
                                selected,
                                theme,
                                select_model_handler(
                                    locked,
                                    popover.clone(),
                                    app.clone(),
                                    provider.local_command.clone(),
                                    provider.provider_id.clone(),
                                    model.id.clone(),
                                ),
                            ));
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
                                .child(provider_mark(
                                    provider.brand,
                                    &provider.name,
                                    if provider.brand == Brand::Custom {
                                        px(14.0)
                                    } else {
                                        px(12.0)
                                    },
                                    theme,
                                ))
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
                            let badge = (provider.default_model.as_deref()
                                == Some(model.id.as_str()))
                            .then(|| tr("默认").to_owned());
                            list = list.child(model_row(
                                id,
                                model.label.clone(),
                                badge,
                                selected,
                                theme,
                                select_model_handler(
                                    locked,
                                    popover.clone(),
                                    app.clone(),
                                    provider.local_command.clone(),
                                    provider.provider_id.clone(),
                                    model.id.clone(),
                                ),
                            ));
                        }
                    }
                }

                let clear_search = search.clone();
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
                            .h(px(30.0))
                            .rounded(px(6.0))
                            .border_1()
                            .border_color(theme.line)
                            .bg(theme.canvas)
                            .child(
                                div().pl(px(8.0)).pr(px(4.0)).child(
                                    Icon::new(IconName::Search)
                                        .size(px(13.0))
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
                            )
                            .when(!query.is_empty(), |el| {
                                el.child(
                                    div().pr(px(3.0)).child(
                                        small_icon_button(
                                            "ai-models-clear-search",
                                            IconName::X,
                                            tr("清除搜索"),
                                        )
                                        .on_click(
                                            move |_, window, cx| {
                                                clear_search.update(cx, |input, cx| {
                                                    input.set_value("", window, cx)
                                                });
                                            },
                                        ),
                                    ),
                                )
                            }),
                    );
                let refresh_app = app.clone();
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
                        .w(px(30.0))
                        .h(px(30.0))
                        .loading(refreshing)
                        .disabled(saving || refreshing)
                        .on_click(move |_, window, cx| {
                            if refresh_is_api {
                                let target = refresh_target.clone();
                                let _ = refresh_app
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
                        .w(px(30.0))
                        .h(px(30.0))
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
                        .child(list.overflow_y_scrollbar()),
                );
                panel = panel.child(body);

                if effort_enabled {
                    let displayed_effort = clamp_effort_level(&current_effort, &effective_levels);
                    let current_effort_text = if displayed_effort.is_empty() {
                        if let Some(eff) =
                            selected_provider.and_then(|p| p.default_effort.as_deref())
                        {
                            format!("{} ({})", tr("默认"), effort_short_label(eff))
                        } else {
                            tr("默认").to_owned()
                        }
                    } else {
                        effort_short_label(&displayed_effort).to_owned()
                    };
                    let default_tip = selected_provider
                        .and_then(|p| p.default_effort.as_deref())
                        .map(|eff| {
                            format!("{} · {}", tr("沿用 CLI 默认"), effort_short_label(eff))
                        });
                    let mut segments: Vec<(String, &'static str)> =
                        vec![(String::new(), tr("默认"))];
                    for level in &effective_levels {
                        segments.push((level.clone(), effort_short_label(level)));
                    }
                    panel = panel.child(
                        div()
                            .min_h(px(64.0))
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .px(px(12.0))
                            .py(px(8.0))
                            .border_t_1()
                            .border_color(theme.line_soft)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(5.0))
                                            .child(
                                                Icon::new(IconName::Brain)
                                                    .size(px(13.0))
                                                    .text_color(theme.secondary_text()),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(theme.secondary_text())
                                                    .child(tr("推理强度")),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.0))
                                            .text_color(theme.secondary_text())
                                            .child(current_effort_text),
                                    ),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .gap(px(2.0))
                                    .p(px(2.0))
                                    .rounded(px(6.0))
                                    .bg(theme.canvas)
                                    .border_1()
                                    .border_color(theme.line_soft)
                                    .children(segments.into_iter().map(|(level, seg_label)| {
                                        let is_selected = displayed_effort == level;
                                        let effort_app = app.clone();
                                        let level_value = level.clone();
                                        div().flex_1().min_w_0().child(
                                            Button::new(
                                                NativeButton::new(SharedString::from(format!(
                                                    "ai-effort-seg-{level}"
                                                )))
                                                .xsmall()
                                                .w_full()
                                                .h(px(24.0))
                                                .px(px(4.0))
                                                .rounded(px(4.0))
                                                .text_size(px(11.0))
                                                .font_weight(if is_selected {
                                                    FontWeight::SEMIBOLD
                                                } else {
                                                    FontWeight::MEDIUM
                                                })
                                                .label(seg_label),
                                            )
                                            .ghost()
                                            .selected(is_selected)
                                            .when(is_selected, |el| {
                                                el.bg(theme.primary_soft)
                                                    .text_color(theme.accent_text())
                                            })
                                            .when(!is_selected, |el| {
                                                el.text_color(theme.secondary_text())
                                            })
                                            .when(level.is_empty(), |el| {
                                                el.when_some(default_tip.clone(), |el, tip| {
                                                    el.tooltip(tip)
                                                })
                                            })
                                            .disabled(saving || locked)
                                            .on_click(
                                                move |_, _, cx| {
                                                    let _ = effort_app.update(cx, |app, cx| {
                                                        app.set_reasoning_effort(
                                                            level_value.as_str(),
                                                            cx,
                                                        )
                                                    });
                                                },
                                            ),
                                        )
                                    })),
                            ),
                    );
                } else {
                    panel = panel.child(
                        div()
                            .min_h(px(64.0))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .px(px(12.0))
                            .py(px(8.0))
                            .border_t_1()
                            .border_color(theme.line_soft)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .child(
                                        Icon::new(IconName::Brain)
                                            .size(px(13.0))
                                            .text_color(theme.secondary_text()),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme.secondary_text())
                                            .child(tr("推理强度")),
                                    ),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.secondary_text())
                                    .child(tr("当前不支持")),
                            ),
                    );
                }
                enter_popover_above(panel, "ai-model-picker-enter", cx)
            });
        div()
            .w_full()
            .max_w(px(236.0))
            .min_w_0()
            .child(popover)
            .into_any_element()
    }
}

fn rail_group_label(text: &'static str, theme: &KunTheme) -> AnyElement {
    div()
        .text_size(px(9.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.secondary_text())
        .child(text)
        .into_any_element()
}

fn render_rail_item(
    provider: &PickerProvider,
    selected: bool,
    workspace: &WeakEntity<AiPanel>,
    search: &Entity<InputState>,
    theme: &KunTheme,
) -> AnyElement {
    let key = provider.key.clone();
    let workspace = workspace.clone();
    let search = search.clone();
    let kind_label = if provider.is_local() {
        tr("本地 CLI")
    } else {
        "API"
    };
    let tooltip = format!("{} · {kind_label}", provider.name);
    let icon = provider_mark(
        provider.brand,
        &provider.name,
        if provider.brand == Brand::Custom {
            px(20.0)
        } else {
            px(18.0)
        },
        theme,
    );
    div()
        .relative()
        .w_full()
        .flex()
        .justify_center()
        .when(selected, |el| {
            el.child(
                div()
                    .absolute()
                    .left(px(0.0))
                    .top(px(9.0))
                    .w(px(3.0))
                    .h(px(18.0))
                    .rounded_r_full()
                    .bg(theme.primary),
            )
        })
        .child(
            div()
                .relative()
                .size(px(36.0))
                .child(
                    Button::new(
                        NativeButton::new(SharedString::from(format!(
                            "ai-provider-tab-{}",
                            provider.key
                        )))
                        .xsmall()
                        .w(px(36.0))
                        .h(px(36.0))
                        .rounded(px(8.0))
                        .accessibility_label(provider.name.clone()),
                    )
                    .ghost()
                    .selected(selected)
                    .when(selected, |el| {
                        el.bg(theme.surface).border_1().border_color(theme.line)
                    })
                    .tooltip(tooltip)
                    .child(div().flex().items_center().justify_center().child(icon))
                    .on_click(move |_, window, cx| {
                        search.update(cx, |input, cx| input.set_value("", window, cx));
                        let _ = workspace.update(cx, |workspace, cx| {
                            workspace.copilot.model_picker.selected_provider = Some(key.clone());
                            cx.notify();
                        });
                    }),
                )
                .when(provider.active, |el| {
                    el.child(
                        div()
                            .absolute()
                            .top(px(3.0))
                            .right(px(3.0))
                            .size(px(7.0))
                            .rounded_full()
                            .bg(theme.accent_text())
                            .border_1()
                            .border_color(if selected {
                                theme.surface
                            } else {
                                theme.canvas
                            }),
                    )
                }),
        )
        .into_any_element()
}

fn model_row(
    id: SharedString,
    label: impl Into<SharedString>,
    badge: Option<String>,
    selected: bool,
    theme: &KunTheme,
    on_click: impl Fn(&mut Window, &mut gpui_kit::App) + 'static,
) -> AnyElement {
    let label = label.into();
    Button::new(
        NativeButton::new(id)
            .xsmall()
            .w_full()
            .h(px(30.0))
            .px(px(8.0))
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
        el.bg(theme.primary_soft).text_color(theme.accent_text())
    })
    .child(
        div()
            .flex()
            .items_center()
            .w_full()
            .min_w_0()
            .justify_between()
            .gap(px(6.0))
            .child(div().min_w_0().flex_1().truncate().child(label))
            .when_some(badge, |el, badge| {
                el.child(
                    div()
                        .flex_shrink_0()
                        .max_w(px(130.0))
                        .truncate()
                        .px(px(5.0))
                        .py(px(1.0))
                        .rounded(px(4.0))
                        .bg(if selected {
                            theme.primary.opacity(0.15)
                        } else {
                            theme.canvas
                        })
                        .text_size(px(10.0))
                        .text_color(if selected {
                            theme.accent_text()
                        } else {
                            theme.secondary_text()
                        })
                        .child(badge),
                )
            })
            .when(selected, |el| {
                el.child(
                    Icon::new(IconName::Check)
                        .size(px(13.0))
                        .flex_shrink_0()
                        .text_color(theme.accent_text()),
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
        .py(px(28.0))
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
        let supports_effort = matches!(command, "codex" | "claude" | "agy");
        kun_core::ai::LocalCliOption {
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
            ..Default::default()
        }];
        let providers = picker_providers(&catalog);
        assert_eq!(providers.len(), 3);
        let codex = providers.iter().find(|p| p.key == "local:codex").unwrap();
        assert!(codex.active);
        assert_eq!(codex.selected_model, "gpt-5.4");
        assert_eq!(codex.brand, Brand::OpenAi);
        assert!(codex.supports_effort);
        assert_eq!(
            codex.effort_levels,
            vec!["low", "medium", "high", "xhigh", "max"]
        );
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
    fn omits_unconfigured_virtual_provider_when_local_cli_exists() {
        let mut catalog = AiProviders::default();
        catalog.current.mode = "local".into();
        catalog.current.local_command = "codex".into();
        catalog.local = vec![local_option("codex", "Codex")];
        let providers = picker_providers(&catalog);
        assert_eq!(providers.len(), 1);
        assert_eq!(providers[0].key, "local:codex");
    }

    #[test]
    fn legacy_deepseek_api_provider_uses_deepseek_brand_in_picker() {
        let mut catalog = AiProviders::default();
        catalog.current.mode = "local".into();
        catalog.current.local_command = "codex".into();
        catalog.current.openai_base_url = "https://api.deepseek.com".into();
        catalog.current.openai_model = "deepseek-v4-flash".into();
        catalog.current.openai_models = vec!["deepseek-v4-flash".into()];
        catalog.local = vec![local_option("codex", "Codex")];
        let providers = picker_providers(&catalog);
        assert_eq!(providers.len(), 2);
        let api = providers.iter().find(|p| !p.is_local()).unwrap();
        assert_eq!(api.brand, Brand::DeepSeek);
        assert_eq!(api.name, "DeepSeek");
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
                ..Default::default()
            },
            AiApiProvider {
                id: "p-ds".into(),
                name: "DeepSeek".into(),
                kind: "deepseek".into(),
                base_url: "https://api.deepseek.com".into(),
                api_key: String::new(),
                models: vec!["deepseek-chat".into()],
                multi_modal: false,
                ..Default::default()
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

    #[test]
    fn picker_effective_effort_levels_follow_selected_model() {
        let mut catalog = AiProviders::default();
        catalog.current.mode = "local".into();
        catalog.current.local_command = "agy".into();
        catalog.current.local_model = "gemini-pro-orchestrator-neon".into();
        catalog.local = vec![kun_core::ai::LocalCliOption {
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
            effort_levels: ["low", "medium", "high", "xhigh"]
                .into_iter()
                .map(str::to_owned)
                .collect(),
            supports_effort: true,
        }];
        let providers = picker_providers(&catalog);
        assert!(providers[0].effective_effort_levels().is_empty());

        catalog.current.local_model = "gemini-4-neon".into();
        let providers = picker_providers(&catalog);
        assert_eq!(
            providers[0].effective_effort_levels(),
            vec!["low", "medium", "high", "xhigh"]
        );
    }

    #[test]
    fn trigger_tooltip_uses_friendly_display_name_for_local_model() {
        let mut catalog = AiProviders::default();
        catalog.current.mode = "local".into();
        catalog.current.local_command = "agy".into();
        catalog.current.local_model = "gemini-pro-orchestrator-neon".into();
        catalog.local = vec![kun_core::ai::LocalCliOption {
            label: "Antigravity",
            command: "agy",
            path: Some("bin/agy".into()),
            default_model: None,
            default_effort: None,
            models: vec![LocalCliModel {
                id: "gemini-pro-orchestrator-neon".into(),
                label: "Orchestrator (Neon)".into(),
                effort_levels: Some(Vec::new()),
            }],
            effort_levels: Vec::new(),
            supports_effort: true,
        }];
        assert_eq!(
            trigger_tooltip(&catalog),
            "Antigravity · Orchestrator (Neon)"
        );
    }
}
