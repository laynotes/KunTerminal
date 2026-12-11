use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::{AnyElement, App, SharedString, Window, div, prelude::*, px};
use kun_core::ConfigLoadResult;

use crate::theme::{KunTheme, ThemeMode};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsTab {
    Basic,
    Terminal,
    Ai,
    About,
}

pub fn render_settings_view(
    active_tab: SettingsTab,
    theme: &KunTheme,
    font_size: f32,
    config_info: &ConfigLoadResult,
    on_select_tab: impl Fn(SettingsTab, &mut Window, &mut App) + Clone + 'static,
    on_set_theme: impl Fn(ThemeMode, &mut Window, &mut App) + Clone + 'static,
    on_set_font_size: impl Fn(f32, &mut Window, &mut App) + Clone + 'static,
) -> AnyElement {
    let tabs = [
        (
            SettingsTab::Basic,
            "基础设置",
            "主题外观、语言与本地默认目录",
            IconName::SlidersHorizontal,
        ),
        (
            SettingsTab::Terminal,
            "终端设置",
            "字体大小、配色方案与滚动缓冲",
            IconName::Terminal,
        ),
        (
            SettingsTab::Ai,
            "AI 设置",
            "Provider、OpenAI 与本地 CLI 配置",
            IconName::Bot,
        ),
        (
            SettingsTab::About,
            "关于",
            "架构版本、运行模式与兼容信息",
            IconName::Info,
        ),
    ];

    div()
        .size_full()
        .flex()
        .flex_col()
        .bg(theme.canvas)
        .text_color(theme.text)
        .child(
            // Header matching SettingsWorkspace.jsx
            div()
                .px(px(16.0))
                .py(px(16.0))
                .bg(theme.surface)
                .border_b_1()
                .border_color(theme.line)
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            Icon::new(IconName::Settings)
                                .size(px(17.0))
                                .text_color(theme.primary),
                        )
                        .child(
                            div()
                                .text_base()
                                .font_weight(gpui_kit::FontWeight::BOLD)
                                .child("系统设置"),
                        ),
                )
                .child(
                    div()
                        .px(px(12.0))
                        .py(px(6.0))
                        .rounded(px(4.0))
                        .bg(theme.canvas)
                        .border_1()
                        .border_color(theme.line_soft)
                        .text_xs()
                        .text_color(theme.muted_strong)
                        .child(if config_info.loaded_from_disk {
                            "本地 config.json"
                        } else {
                            "默认配置"
                        }),
                ),
        )
        .child(
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_row()
                .child(
                    // Left aside (224px matching SettingsWorkspace.jsx w-52/w-60)
                    div()
                        .w(px(224.0))
                        .h_full()
                        .flex_shrink_0()
                        .bg(theme.surface)
                        .border_r_1()
                        .border_color(theme.line)
                        .p(px(12.0))
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .children(tabs.into_iter().enumerate().map(|(idx, (tab, label, desc, icon))| {
                            let selected = tab == active_tab;
                            let cb = on_select_tab.clone();
                            div()
                                .id(SharedString::from(format!("settings-tab-{idx}")))
                                .px(px(12.0))
                                .py(px(10.0))
                                .rounded(px(4.0))
                                .border_1()
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .gap(px(10.0))
                                .when(selected, |el| {
                                    el.border_color(theme.primary)
                                        .bg(theme.primary_soft)
                                        .text_color(theme.accent_text())
                                })
                                .when(!selected, |el| {
                                    el.border_color(gpui_kit::transparent_black())
                                        .text_color(theme.muted_strong)
                                        .hover(|h| h.bg(theme.surface_hover).text_color(theme.text))
                                })
                                .on_click(move |_, window, cx| cb(tab, window, cx))
                                .child(Icon::new(icon).size(px(16.0)))
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .min_w_0()
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                                .child(label),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(theme.secondary_text())
                                                .truncate()
                                                .child(desc),
                                        ),
                                )
                        })),
                )
                .child(
                    div()
                        .flex_1()
                        .p(px(24.0))
                        .flex()
                        .flex_col()
                        .gap(px(16.0))
                        .child(match active_tab {
                            SettingsTab::Basic => render_basic_panel(
                                theme,
                                config_info,
                                on_set_theme,
                            ),
                            SettingsTab::Terminal => {
                                render_terminal_panel(theme, font_size, on_set_font_size)
                            }
                            SettingsTab::Ai => render_ai_settings_panel(theme, config_info),
                            SettingsTab::About => render_about_panel(theme, config_info),
                        }),
                ),
        )
        .into_any_element()
}

fn setting_card(theme: &KunTheme, title: &'static str, content: AnyElement) -> AnyElement {
    div()
        .p(px(16.0))
        .rounded(px(8.0))
        .bg(theme.surface)
        .border_1()
        .border_color(theme.line)
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(
            div()
                .text_sm()
                .font_weight(gpui_kit::FontWeight::BOLD)
                .text_color(theme.text)
                .child(title),
        )
        .child(content)
        .into_any_element()
}

fn render_basic_panel(
    theme: &KunTheme,
    config_info: &ConfigLoadResult,
    on_set_theme: impl Fn(ThemeMode, &mut Window, &mut App) + Clone + 'static,
) -> AnyElement {
    let dark_cb = on_set_theme.clone();
    let light_cb = on_set_theme;

    div()
        .flex()
        .flex_col()
        .gap(px(16.0))
        .child(setting_card(
            theme,
            "界面主题（沿用原版双色令牌）",
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(
                    div()
                        .id("settings-theme-dark-btn")
                        .px(px(14.0))
                        .py(px(8.0))
                        .rounded(px(6.0))
                        .border_1()
                        .cursor_pointer()
                        .text_xs()
                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                        .when(theme.mode == ThemeMode::Dark, |el| {
                            el.bg(theme.primary)
                                .border_color(theme.primary)
                                .text_color(theme.text_inverse)
                        })
                        .when(theme.mode != ThemeMode::Dark, |el| {
                            el.bg(theme.canvas)
                                .border_color(theme.line)
                                .text_color(theme.text)
                        })
                        .on_click(move |_, window, cx| dark_cb(ThemeMode::Dark, window, cx))
                        .child("深色主题 (Dark)"),
                )
                .child(
                    div()
                        .id("settings-theme-light-btn")
                        .px(px(14.0))
                        .py(px(8.0))
                        .rounded(px(6.0))
                        .border_1()
                        .cursor_pointer()
                        .text_xs()
                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                        .when(theme.mode == ThemeMode::Light, |el| {
                            el.bg(theme.primary)
                                .border_color(theme.primary)
                                .text_color(theme.text_inverse)
                        })
                        .when(theme.mode != ThemeMode::Light, |el| {
                            el.bg(theme.canvas)
                                .border_color(theme.line)
                                .text_color(theme.text)
                        })
                        .on_click(move |_, window, cx| light_cb(ThemeMode::Light, window, cx))
                        .child("浅色主题 (Light)"),
                )
                .into_any_element(),
        ))
        .child(setting_card(
            theme,
            "配置文件",
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_strong)
                        .child(format!("路径: {}", config_info.path.display())),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.secondary_text())
                        .child(format!(
                            "状态: {}（连接数: {}）",
                            if config_info.loaded_from_disk {
                                "已加载本地配置"
                            } else {
                                "使用默认参数"
                            },
                            config_info.state.connections.len()
                        )),
                )
                .into_any_element(),
        ))
        .into_any_element()
}

fn render_terminal_panel(
    theme: &KunTheme,
    font_size: f32,
    on_set_font_size: impl Fn(f32, &mut Window, &mut App) + Clone + 'static,
) -> AnyElement {
    let dec_cb = on_set_font_size.clone();
    let inc_cb = on_set_font_size.clone();
    let reset_cb = on_set_font_size;

    setting_card(
        theme,
        "终端字体大小（快捷键 Cmd + / - / 0）",
        div()
            .flex()
            .items_center()
            .gap(px(12.0))
            .child(
                div()
                    .id("font-dec-btn")
                    .px(px(12.0))
                    .py(px(6.0))
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(theme.line)
                    .bg(theme.canvas)
                    .cursor_pointer()
                    .text_xs()
                    .font_weight(gpui_kit::FontWeight::BOLD)
                    .on_click(move |_, window, cx| dec_cb(font_size - 1.0, window, cx))
                    .child("-"),
            )
            .child(
                div()
                    .text_sm()
                    .font_weight(gpui_kit::FontWeight::BOLD)
                    .child(format!("{} px", font_size.round() as i32)),
            )
            .child(
                div()
                    .id("font-inc-btn")
                    .px(px(12.0))
                    .py(px(6.0))
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(theme.line)
                    .bg(theme.canvas)
                    .cursor_pointer()
                    .text_xs()
                    .font_weight(gpui_kit::FontWeight::BOLD)
                    .on_click(move |_, window, cx| inc_cb(font_size + 1.0, window, cx))
                    .child("+"),
            )
            .child(
                div()
                    .id("font-reset-btn")
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(6.0))
                    .text_xs()
                    .text_color(theme.primary)
                    .cursor_pointer()
                    .on_click(move |_, window, cx| reset_cb(14.0, window, cx))
                    .child("恢复 14px"),
            )
            .into_any_element(),
    )
}

fn render_ai_settings_panel(theme: &KunTheme, config_info: &ConfigLoadResult) -> AnyElement {
    let ai = &config_info.state.settings.ai;
    setting_card(
        theme,
        "AI 配置预览（M5 接入全 Rust kun-ai）",
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .text_xs()
            .text_color(theme.muted_strong)
            .child(format!(
                "当前模式: {}",
                if ai.mode.is_empty() {
                    "local"
                } else {
                    &ai.mode
                }
            ))
            .child(format!(
                "OpenAI BaseURL: {}",
                if ai.openai_base_url.is_empty() {
                    "https://api.openai.com"
                } else {
                    &ai.openai_base_url
                }
            ))
            .child(format!(
                "OpenAI Model: {}",
                if ai.openai_model.is_empty() {
                    "--"
                } else {
                    &ai.openai_model
                }
            ))
            .into_any_element(),
    )
}

fn render_about_panel(theme: &KunTheme, config_info: &ConfigLoadResult) -> AnyElement {
    setting_card(
        theme,
        "KunTerminal · Rust + GPUI 重构版 (M1)",
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .text_xs()
            .text_color(theme.muted_strong)
            .child("UI 框架: GPUI (gpui-kit 0.13.0 / gpui-pre 0.3.16)")
            .child("终端引擎: alacritty_terminal 0.26.0 + portable-pty 0.9.0")
            .child("当前运行模式: In-Process Local Terminal (M3 将支持常驻 daemon)")
            .child(format!(
                "已识别旧配置命令数: {}，连接数: {}",
                config_info.state.commands.commands.len(),
                config_info.state.connections.len()
            ))
            .into_any_element(),
    )
}
