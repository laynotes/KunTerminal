use gpui_kit::assets::IconName;
use gpui_kit::base::motion;
use gpui_kit::component::Icon;
use gpui_kit::component::accordion::Accordion;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::input::Input;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::select::Select;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme, Disableable, Selectable, Sizable};
use gpui_kit::{AnyElement, App, SharedString, WeakEntity, Window, div, prelude::*, px};
use kun_core::ConfigLoadResult;

use super::controls::{action_button, compact_button, icon_button, list_button, toggle_button};
use crate::app::{KunTerminalApp, preferences::PreferenceInputs};
use crate::i18n::tr;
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
    daemon_running: bool,
    preferences: &PreferenceInputs,
    ai_settings: &crate::app::ai_settings::AiSettingsUi,
    app: WeakEntity<KunTerminalApp>,
    window: &mut Window,
    cx: &mut App,
    on_select_tab: impl Fn(SettingsTab, &mut Window, &mut App) + Clone + 'static,
    on_set_theme: impl Fn(ThemeMode, &mut Window, &mut App) + Clone + 'static,
    on_set_font_size: impl Fn(f32, &mut Window, &mut App) + Clone + 'static,
) -> AnyElement {
    let active_idx = match active_tab {
        SettingsTab::Basic => 0,
        SettingsTab::Terminal => 1,
        SettingsTab::Ai => 2,
        SettingsTab::About => 3,
    };
    let (indicator_duration, indicator_easing) = {
        let motion = cx.theme().motion_tokens();
        (motion.duration_normal, motion.easing_move.clone())
    };
    let indicator_y = motion::transition(
        "settings-tab-indicator",
        px(active_idx as f32 * 42.0 + 9.0),
        motion::Transition::new(indicator_duration).easing(indicator_easing),
        window,
        cx,
    );
    let tabs = [
        (
            SettingsTab::Basic,
            crate::i18n::tr("基础设置"),
            crate::i18n::tr("主题、语言、连接和传输"),
            IconName::SlidersHorizontal,
        ),
        (
            SettingsTab::Terminal,
            crate::i18n::tr("终端设置"),
            crate::i18n::tr("字号与字体"),
            IconName::Terminal,
        ),
        (
            SettingsTab::Ai,
            crate::i18n::tr("AI 设置"),
            crate::i18n::tr("API 提供商与本地 CLI 配置"),
            IconName::Bot,
        ),
        (
            SettingsTab::About,
            crate::i18n::tr("关于"),
            crate::i18n::tr("架构版本、运行模式与兼容信息"),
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
                                .text_color(theme.accent_text()),
                        )
                        .child(
                            div()
                                .text_base()
                                .font_weight(gpui_kit::FontWeight::BOLD)
                                .child(crate::i18n::tr("系统设置")),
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
                            crate::i18n::tr("本地 config.json")
                        } else {
                            crate::i18n::tr("默认配置")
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
                        .child(
                            div()
                                .relative()
                                .flex()
                                .flex_col()
                                .gap(px(6.0))
                                .children(tabs.into_iter().enumerate().map(
                                    |(idx, (tab, label, desc, icon))| {
                                        let selected = tab == active_tab;
                                        let cb = on_select_tab.clone();
                                        list_button(
                                            SharedString::from(format!("settings-tab-{idx}")),
                                            label,
                                            Some(icon),
                                        )
                                        .small()
                                        .ghost()
                                        .border_1()
                                        .w_full()
                                        .h(px(36.0))
                                        .selected(selected)
                                        .tooltip(desc)
                                        .when(!selected, |el| {
                                            el.border_color(gpui_kit::transparent_black())
                                        })
                                        .when(selected, |el| {
                                            el.bg(theme.primary_soft)
                                                .text_color(theme.accent_text())
                                                .border_color(theme.primary)
                                        })
                                        .on_click(move |_, window, cx| cb(tab, window, cx))
                                    },
                                ))
                                .child(
                                    div()
                                        .absolute()
                                        .left(px(0.0))
                                        .top(indicator_y)
                                        .w(px(3.0))
                                        .h(px(18.0))
                                        .rounded_r(px(3.0))
                                        .bg(theme.primary),
                                ),
                        ),
                )
                .child(
                    div()
                        .id("settings-scroll")
                        .flex_1()
                        .min_h_0()
                        .min_w_0()
                        .p(px(20.0))
                        .flex()
                        .flex_col()
                        .overflow_y_scrollbar()
                        .child(
                            div().w_full().max_w(px(860.0)).child(match active_tab {
                                SettingsTab::Basic => div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(12.0))
                                    .child(render_basic_panel(theme, config_info, app.clone(), on_set_theme))
                                    .child(render_preferences(
                                        theme,
                                        config_info,
                                        preferences,
                                        app,
                                        true,
                                        cx,
                                    ))
                                    .into_any_element(),
                                SettingsTab::Terminal => div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(12.0))
                                    .child(render_terminal_panel(
                                        theme,
                                        font_size,
                                        on_set_font_size,
                                    ))
                                    .child(render_preferences(
                                        theme,
                                        config_info,
                                        preferences,
                                        app,
                                        false,
                                        cx,
                                    ))
                                    .into_any_element(),
                                SettingsTab::Ai => crate::app::ai_settings::render_ai_settings(
                                    ai_settings,
                                    config_info,
                                    app,
                                    theme,
                                    cx,
                                ),
                                SettingsTab::About => div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(12.0))
                                    .child(render_about_panel(theme, config_info, daemon_running))
                                    .child(font_licenses(theme, preferences.font_license, app))
                                    .into_any_element(),
                            }),
                        ),
                ),
        )
        .into_any_element()
}

fn render_preferences(
    theme: &KunTheme,
    info: &ConfigLoadResult,
    inputs: &PreferenceInputs,
    app: WeakEntity<KunTerminalApp>,
    general: bool,
    cx: &App,
) -> AnyElement {
    let saved = &info.state.settings;
    let keepalive = inputs.keepalive.read(cx).value().trim().parse::<i32>();
    let transfers = inputs.transfers.read(cx).value().trim().parse::<i32>();
    let edited = if general {
        keepalive != Ok(saved.keepalive) || transfers != Ok(saved.max_transfers)
    } else {
        inputs.font.as_ref().is_some_and(|font| font.value(cx) != saved.terminal_font_family)
    };
    let form = if general {
        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(setting_row(
                theme,
                tr("界面语言"),
                div()
                    .flex()
                    .gap(px(6.0))
                    .children([("zh", "中文"), ("en", "English")].map(|(value, title)| {
                        let app = app.clone();
                        toggle_button(value, title, saved.language == value, theme).on_click(
                            move |_, _, cx| {
                                let _ = app.update(cx, |app, cx| app.set_language(value, cx));
                            },
                        )
                    })),
            ))
            .child(setting_row(
                theme,
                tr("SSH 心跳发送间隔（秒）"),
                Input::new(&inputs.keepalive)
                    .small()
                    .w(px(110.0))
                    .aria_label(tr("SSH 心跳发送间隔（秒）")),
            ))
            .child(
                div()
                    .text_xs()
                    .text_color(theme.secondary_text())
                    .child(tr("心跳维持网络连接，无法延长 Shell 的输入时限。新间隔对新建的 SSH 和 SFTP 连接生效。")),
            )
            .child(setting_row(
                theme,
                tr("最大并行传输数"),
                Input::new(&inputs.transfers)
                    .small()
                    .w(px(110.0))
                    .aria_label(tr("最大并行传输数")),
            ))
    } else if let Some(font) = &inputs.font {
        let family = font.preview_family(cx);
        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                div()
                    .w_full()
                    .h(px(34.0))
                    .child(
                        Select::new(&font.select)
                            .w_full()
                            .accessibility_label(tr("终端字体"))
                            .placeholder(tr("选择终端字体"))
                            .search_placeholder(tr("搜索等宽字体"))
                            .menu_max_h(px(340.0))
                            .empty(|_, _| div().p(px(12.0)).text_sm().child(tr("没有匹配的字体"))),
                    ),
            )
            .when(font.is_custom(cx), |form| {
                form.child(Input::new(&font.custom).aria_label(tr("自定义字体组合")))
                    .child(
                        div().text_xs().text_color(theme.secondary_text())
                            .child(tr("可填写多个字体，按顺序尝试。")),
                    )
            })
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .px(px(12.0))
                    .py(px(10.0))
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(theme.line_soft)
                    .bg(theme.canvas)
                    .child(div().text_xs().text_color(theme.secondary_text()).truncate()
                        .child(format!("{} · {family}", tr("字体预览"))))
                    .child(
                        div().font_family(family)
                            .font_features(crate::terminal_fonts::grid_features())
                            .text_size(px(saved.terminal_font_size as f32))
                            .text_color(theme.text)
                            .truncate()
                            .child(if crate::i18n::english() {
                                "AaBb  0O  1lI  0123456789  {} []  =>  ~/src"
                            } else {
                                "中文  AaBb  0O  1lI  0123456789  {} []  =>  ~/src"
                            }),
                    ),
            )
    } else {
        div().h(px(34.0)).flex().items_center().gap(px(8.0))
            .text_sm().text_color(theme.secondary_text())
            .child(Spinner::new().with_size(px(14.0)))
            .child(tr("正在加载字体库…"))
    };
    setting_card(
        theme,
        if general {
            "语言与连接"
        } else {
            tr("终端字体")
        },
        form.when_some(inputs.error.clone(), |el, error| {
            el.child(
                div()
                    .rounded(px(4.0))
                    .p(px(7.0))
                    .bg(theme.danger_soft)
                    .text_xs()
                    .text_color(theme.error_text())
                    .child(crate::i18n::error(&error)),
            )
        })
        .child(
            div()
                .flex()
                .items_center()
                .justify_end()
                .gap(px(8.0))
                .pt(px(6.0))
                .border_t_1()
                .border_color(theme.line_soft)
                .when(edited, |el| {
                    el.child(
                        div()
                            .text_xs()
                            .text_color(theme.warning_text())
                            .child(tr("未保存")),
                    )
                })
                .when(!edited && inputs.saved_group == Some(general), |el| {
                    el.child(
                        div()
                            .text_xs()
                            .text_color(theme.accent_text())
                            .child(tr("已保存")),
                    )
                })
                .child(
                    action_button("save-preferences", tr("保存"))
                        .primary()
                        .icon(IconName::Save)
                        .disabled(!edited)
                        .on_click(move |_, window, cx| {
                            let _ = app.update(cx, |app, cx| {
                                app.save_preference_inputs(general, window, cx)
                            });
                        }),
                ),
        )
        .into_any_element(),
    )
}

fn setting_row(
    theme: &KunTheme,
    title: &'static str,
    control: impl IntoElement,
) -> impl IntoElement {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            div()
                .text_xs()
                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                .text_color(theme.text)
                .child(title),
        )
        .child(control)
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
                .child(tr(title)),
        )
        .child(content)
        .into_any_element()
}

fn render_basic_panel(
    theme: &KunTheme,
    config_info: &ConfigLoadResult,
    app: WeakEntity<KunTerminalApp>,
    on_set_theme: impl Fn(ThemeMode, &mut Window, &mut App) + Clone + 'static,
) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(setting_card(
            theme,
            "界面主题",
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(div().flex().gap(px(8.0)).flex_wrap().children(
                    [
                        (ThemeMode::Light, IconName::Sun, tr("浅色主题")),
                        (ThemeMode::Dark, IconName::Moon, tr("深色主题")),
                    ]
                    .into_iter()
                    .map(|(mode, icon, label)| {
                        let cb = on_set_theme.clone();
                        let active = mode == theme.mode;
                        toggle_button(mode.as_str(), label, active, theme)
                            .icon(icon)
                            .on_click(move |_, window, cx| cb(mode, window, cx))
                    }),
                ))
                .child(
                    Switch::new("interface-animations")
                        .small()
                        .label(tr("界面动效"))
                        .checked(config_info.state.settings.enable_animate)
                        .tooltip(tr("开启后遵循系统的减少动态效果设置"))
                        .on_change(move |enabled, _, cx| {
                            let _ = app.update(cx, |app, cx| app.set_animations(*enabled, cx));
                        }),
                )
                .into_any_element(),
        ))
        .child(setting_card(
            theme,
            crate::i18n::tr("配置文件"),
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_strong)
                        .child(format!("{}: {}", tr("路径"), config_info.path.display())),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.secondary_text())
                        .child(format!(
                            "{}: {}  ·  {}: {}",
                            tr("状态"),
                            if config_info.loaded_from_disk {
                                crate::i18n::tr("已加载本地配置")
                            } else {
                                crate::i18n::tr("使用默认参数")
                            },
                            tr("连接数"),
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
    setting_card(
        theme,
        "终端字号",
        div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(
                icon_button("font-dec-btn", IconName::Minus, tr("减小字号"))
                    .outline()
                    .disabled(font_size <= 10.0)
                    .on_click(move |_, window, cx| dec_cb(font_size - 1.0, window, cx)),
            )
            .child(
                div()
                    .w(px(48.0))
                    .text_center()
                    .text_sm()
                    .font_family("monospace")
                    .child(format!("{} px", font_size.round() as i32)),
            )
            .child(
                icon_button("font-inc-btn", IconName::Plus, tr("增大字号"))
                    .outline()
                    .disabled(font_size >= 32.0)
                    .on_click(move |_, window, cx| inc_cb(font_size + 1.0, window, cx)),
            )
            .child(
                compact_button("font-reset-btn", tr("恢复 14px"))
                    .ghost()
                    .disabled(font_size == 14.0)
                    .on_click(move |_, window, cx| on_set_font_size(14.0, window, cx)),
            )
            .into_any_element(),
    )
}

fn render_about_panel(
    theme: &KunTheme,
    config_info: &ConfigLoadResult,
    daemon_running: bool,
) -> AnyElement {
    setting_card(
        theme,
        "KunTerminal",
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .text_xs()
            .text_color(theme.muted_strong)
            .child(format!("{}: GPUI (gpui-kit 0.13.0 / gpui-pre 0.3.16)", tr("UI 框架")))
            .child(format!("{}: alacritty_terminal 0.26.0 + portable-pty 0.9.0", tr("终端引擎")))
            .child(if daemon_running {
                tr("当前运行模式：独立会话服务")
            } else {
                tr("当前运行模式：进程内会话")
            })
            .child(format!(
                "{}: {}  ·  {}: {}",
                tr("已识别旧配置命令数"),
                config_info.state.commands.commands.len(),
                tr("连接数"),
                config_info.state.connections.len()
            ))
            .into_any_element(),
    )
}


fn font_licenses(
    theme: &KunTheme,
    expanded: Option<usize>,
    app: WeakEntity<KunTerminalApp>,
) -> AnyElement {
    let mut list = Accordion::new("font-licenses").small().on_toggle_click(move |opened, _, cx| {
        let _ = app.update(cx, |app, cx| {
            app.show_font_license(opened.first().copied(), cx);
        });
    });
    for (index, font) in crate::terminal_fonts::BUNDLED.iter().enumerate() {
        list = list.item(|row| {
            row.title(format!("{}  ·  {}", font.family, font.version))
                .open(expanded == Some(index))
                .child(div().w_full().text_xs().text_color(theme.muted_strong).child(font.license))
        });
    }
    setting_card(theme, "内置字体许可", list.into_any_element())
}
