mod mcp;

use gpui_kit::assets::IconName;
use gpui_kit::base::{TestSupportExt, motion};
use gpui_kit::component::Icon;
use gpui_kit::component::accordion::Accordion;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::input::{Input, NumberInput};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::select::Select;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme, Disableable, Selectable, Sizable};
use gpui_kit::{
    AnyElement, App, FontWeight, SharedString, WeakEntity, Window, div, prelude::*, px,
};
use kun_core::ConfigLoadResult;

use super::controls::{compact_button, icon_button, list_button, toggle_button};
use crate::app::{KunTerminalApp, preferences::PreferenceInputs};
use crate::i18n::tr;
use crate::terminal_view::history::History;
use crate::theme::{AppearanceMode, KunTheme, ThemeChoice, ThemeSkin};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsTab {
    Basic,
    Terminal,
    QuickActions,
    Ai,
    Diagnostics,
    Mcp,
    About,
}

pub fn render_settings_view(
    active_tab: SettingsTab,
    theme: &KunTheme,
    theme_choice: ThemeChoice,
    font_size: f32,
    config_info: &ConfigLoadResult,
    daemon_running: bool,
    preferences: &PreferenceInputs,
    ai_settings: &crate::app::ai_settings::AiSettingsUi,
    app: WeakEntity<KunTerminalApp>,
    window: &mut Window,
    cx: &mut App,
    on_select_tab: impl Fn(SettingsTab, &mut Window, &mut App) + Clone + 'static,
    on_set_appearance: impl Fn(AppearanceMode, &mut Window, &mut App) + Clone + 'static,
    on_set_skin: impl Fn(ThemeSkin, &mut Window, &mut App) + Clone + 'static,
    on_set_font_size: impl Fn(f32, &mut Window, &mut App) + Clone + 'static,
) -> AnyElement {
    let active_idx = match active_tab {
        SettingsTab::Basic => 0,
        SettingsTab::Terminal => 1,
        SettingsTab::QuickActions => 2,
        SettingsTab::Ai => 3,
        SettingsTab::Mcp => 4,
        SettingsTab::Diagnostics => 5,
        SettingsTab::About => 6,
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
            crate::i18n::tr("主题、语言、连接与会话服务"),
            IconName::SlidersHorizontal,
        ),
        (
            SettingsTab::Terminal,
            crate::i18n::tr("终端设置"),
            crate::i18n::tr("字号与字体"),
            IconName::Terminal,
        ),
        (
            SettingsTab::QuickActions,
            tr("快捷操作"),
            tr("命令历史、别名与键盘快捷键"),
            IconName::Zap,
        ),
        (
            SettingsTab::Ai,
            crate::i18n::tr("AI 设置"),
            crate::i18n::tr("API 提供商与本地 CLI 配置"),
            IconName::Bot,
        ),
        (
            SettingsTab::Mcp,
            crate::app::mcp::t("MCP 服务", "MCP server"),
            crate::app::mcp::t(
                "本机 AI 客户端接入与操作记录",
                "Local AI clients and activity",
            ),
            IconName::Link,
        ),
        (
            SettingsTab::Diagnostics,
            tr("诊断中心"),
            tr("崩溃连接、AI 运维与 MCP 调用日志"),
            IconName::Activity,
        ),
        (
            SettingsTab::About,
            tr("关于与更新"),
            tr("版本、软件更新与运行模式"),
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
            div()
                .id("settings-header")
                .h(px(40.0))
                .flex_shrink_0()
                .px(px(16.0))
                .bg(theme.surface)
                .border_b_1()
                .border_color(theme.line)
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(
                    Icon::new(IconName::Settings)
                        .size(px(16.0))
                        .text_color(theme.accent_text()),
                )
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(tr("系统设置")),
                )
                .test_support(),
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
                .child(if active_tab == SettingsTab::Ai {
                    div()
                        .id("settings-ai-pane")
                        .flex_1()
                        .min_h_0()
                        .min_w_0()
                        .overflow_hidden()
                        .p(px(16.0))
                        .flex()
                        .flex_col()
                        .child(crate::app::ai_settings::render_ai_settings(
                            ai_settings,
                            config_info,
                            app,
                            theme,
                            cx,
                        ))
                        .into_any_element()
                } else if active_tab == SettingsTab::Diagnostics {
                    div()
                        .id("settings-diagnostics-pane")
                        .flex_1()
                        .min_h_0()
                        .min_w_0()
                        .overflow_hidden()
                        .p(px(16.0))
                        .flex()
                        .flex_col()
                        .child(preferences.diagnostics.render(
                            theme,
                            config_info.state.settings.call_log_retention,
                            app,
                            window,
                        ))
                        .into_any_element()
                } else {
                    div()
                        .id("settings-scroll")
                        .flex_1()
                        .min_h_0()
                        .min_w_0()
                        .p(px(16.0))
                        .flex()
                        .flex_col()
                        .overflow_y_scrollbar()
                        .child(
                            div().w_full().min_w_0().child(match active_tab {
                                SettingsTab::Basic => div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(12.0))
                                    .child(render_basic_panel(
                                        theme,
                                        theme_choice,
                                        config_info,
                                        on_set_appearance,
                                        on_set_skin,
                                    ))
                                    .child(render_preferences(
                                        theme,
                                        config_info,
                                        preferences,
                                        app.clone(),
                                        true,
                                        cx,
                                    ))
                                    .child(render_session_service_card(
                                        theme,
                                        config_info,
                                        daemon_running,
                                        preferences,
                                        app,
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
                                SettingsTab::QuickActions => div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(12.0))
                                    .child(render_automation(theme, preferences, app.clone(), cx))
                                    .child(preferences.shortcuts.render(
                                        theme,
                                        &config_info.state.settings,
                                        app,
                                        cx,
                                    ))
                                    .into_any_element(),
                                SettingsTab::Ai | SettingsTab::Diagnostics => unreachable!(),
                                SettingsTab::Mcp => mcp::render(theme, preferences, app, cx),
                                SettingsTab::About => div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(12.0))
                                    .child(crate::app::updates::render(theme, window, cx))
                                    .child(render_about_panel(
                                        theme,
                                        config_info,
                                        daemon_running,
                                        app.clone(),
                                    ))
                                    .child(font_licenses(theme, preferences.font_license, app))
                                    .into_any_element(),
                            }),
                        )
                        .into_any_element()
                }),
        )
        .into_any_element()
}

fn render_automation(
    theme: &KunTheme,
    inputs: &PreferenceInputs,
    app: WeakEntity<KunTerminalApp>,
    cx: &App,
) -> AnyElement {
    let history = cx.global::<History>();
    let record = tr("自动记录历史命令");
    let aliases = tr("自动应用别名");
    let frequency = tr("高频统计最低次数");
    let row = |title: &'static str, hint: &'static str, control: AnyElement| {
        div()
            .flex()
            .items_center()
            .gap(px(12.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .text_xs()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                    .child(div().text_color(theme.secondary_text()).child(hint)),
            )
            .child(control)
    };
    setting_card(
        theme,
        "全局设置",
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(row(
                record,
                tr("所有窗口共享最近 500 条命令，加密保存在本机。命令前加空格可跳过记录。"),
                Switch::new("settings-record-history")
                    .small()
                    .accessibility_label(record)
                    .checked(history.enabled)
                    .disabled(history.read_only)
                    .on_change(|enabled, _, cx| {
                        cx.global_mut::<History>().set_enabled(*enabled);
                    })
                    .into_any_element(),
            ))
            .child(div().h(px(1.)).bg(theme.line_soft))
            .child(row(
                frequency,
                tr("按当前筛选范围计数，达到此次数的命令才会显示。可设置 1–500 次。"),
                NumberInput::new(&inputs.frequency_min)
                    .small()
                    .flex_none()
                    .w(px(110.))
                    .accessibility_label(frequency)
                    .disabled(history.read_only)
                    .into_any_element(),
            ))
            .when(history.failed, |el| {
                el.child(
                    div().text_xs().text_color(theme.error_text())
                        .child(tr("命令历史读写失败，请检查配置目录及加密密钥。")),
                )
            })
            .child(div().h(px(1.)).bg(theme.line_soft))
            .child(row(
                aliases,
                tr("新建、重连或确认切换用户后自动应用别名，编辑后同步到匹配的会话。关闭后仍可在「快捷命令 → 别名」中手动应用。"),
                Switch::new("settings-auto-apply-aliases")
                    .small()
                    .accessibility_label(aliases)
                    .checked(crate::persistence::auto_apply_aliases(cx))
                    .on_change(move |enabled, window, cx| {
                        let _ = app.update(cx, |app, cx| {
                            app.set_auto_apply_aliases(*enabled, window, cx);
                        });
                    })
                    .into_any_element(),
            ))
            .into_any_element(),
    )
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
    let error = if general {
        inputs.connection_error.or(inputs.error.as_deref())
    } else {
        inputs.error.as_deref()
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
                tr("界面动效"),
                Switch::new("interface-animations")
                    .small()
                    .checked(info.state.settings.enable_animate)
                    .tooltip(tr("开启后遵循系统的减少动态效果设置"))
                    .on_change({
                        let app = app.clone();
                        move |enabled, _, cx| {
                            let _ = app.update(cx, |app, cx| app.set_animations(*enabled, cx));
                        }
                    }),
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
                tr("SSH 自动重连"),
                Switch::new("ssh-auto-reconnect")
                    .small()
                    .checked(saved.ssh_reconnect.enabled)
                    .on_change({
                        let app = app.clone();
                        move |on, _, cx| {
                            let _ = app.update(cx, |app, cx| app.set_auto_reconnect(*on, cx));
                        }
                    }),
            ))
            .child(div().text_xs().text_color(theme.secondary_text())
                .child(tr("仅在网络中断或心跳超时后重试，间隔逐次加倍。可在单个 SSH 连接中覆盖开关。")))
            .child(div().flex().flex_wrap().gap(px(12.)).children([
                ("最多重试次数", &inputs.attempts),
                ("初始间隔（秒）", &inputs.initial_delay),
                ("最大间隔（秒）", &inputs.max_delay),
            ].map(|(label, field)| {
                div().flex_1().min_w(px(112.)).flex().flex_col().gap(px(4.))
                    .text_xs().text_color(theme.secondary_text()).child(tr(label))
                    .child(Input::new(field).small().aria_label(tr(label)))
            })))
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
                div().w_full().h(px(34.0)).child(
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
                        div()
                            .text_xs()
                            .text_color(theme.secondary_text())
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
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.secondary_text())
                            .truncate()
                            .child(format!("{} · {family}", tr("字体预览"))),
                    )
                    .child(
                        div()
                            .font_family(family)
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
        div()
            .h(px(34.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .text_sm()
            .text_color(theme.secondary_text())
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
        form.when_some(error, |el, error| {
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

fn render_session_service_card(
    theme: &KunTheme,
    config_info: &ConfigLoadResult,
    daemon_running: bool,
    preferences: &PreferenceInputs,
    app: WeakEntity<KunTerminalApp>,
) -> AnyElement {
    let saved_enabled = config_info.state.settings.background_session_service;
    let restart_pending = saved_enabled != daemon_running;
    let status_summary = if preferences.daemon_status.running {
        if crate::i18n::english() {
            let n = preferences.daemon_status.sessions;
            let noun = if n == 1 { "session" } else { "sessions" };
            format!("{} · {n} {noun}", tr("后台服务运行中"))
        } else {
            format!(
                "{} · {} 个会话",
                tr("后台服务运行中"),
                preferences.daemon_status.sessions
            )
        }
    } else {
        tr("未检测到运行中的后台服务").to_owned()
    };

    setting_card(
        theme,
        "会话服务",
        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(setting_row(
                theme,
                tr("后台会话常驻"),
                Switch::new("background-session-service")
                    .small()
                    .checked(saved_enabled)
                    .on_change({
                        let app = app.clone();
                        move |enabled, window, cx| {
                            let _ = app.update(cx, |app, cx| {
                                app.set_background_session_service(*enabled, window, cx);
                            });
                        }
                    }),
            ))
            .child(
                div()
                    .text_xs()
                    .text_color(theme.secondary_text())
                    .child(tr("开启后会在后台保留本地和 SSH 会话：关闭窗口时应用常驻系统托盘（macOS 为 Dock），可随时打开窗口并回放输出；点击「退出」会停止后台服务并关闭全部会话。默认关闭以在同进程运行，不残留后台进程。")),
            )
            .child(
                div()
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(6.0))
                    .bg(theme.canvas)
                    .border_1()
                    .border_color(theme.line_soft)
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .text_xs()
                            .child(
                                div()
                                    .text_color(theme.text)
                                    .child(if daemon_running {
                                        tr("当前运行模式：独立会话服务")
                                    } else {
                                        tr("当前运行模式：进程内会话")
                                    }),
                            )
                            .when(restart_pending, |el| {
                                el.child(
                                    div()
                                        .text_color(theme.warning_text())
                                        .child(tr("配置已更改，重启应用后生效")),
                                )
                            })
                            .when(preferences.daemon_status.running || !daemon_running, |el| {
                                el.child(
                                    div()
                                        .text_color(theme.secondary_text())
                                        .child(status_summary),
                                )
                            }),
                    )
                    .when(preferences.daemon_status.running, |el| {
                        el.child(
                            compact_button("stop-session-daemon-btn", tr("停止后台服务"))
                                .danger()
                                .loading(preferences.daemon_stopping)
                                .tooltip(tr("停止仍在后台运行的独立会话服务及其终端会话"))
                                .on_click(move |_, window, cx| {
                                    let _ = app.update(cx, |app, cx| {
                                        app.stop_background_session_service(window, cx);
                                    });
                                }),
                        )
                    }),
            )
            .when_some(preferences.daemon_error.as_deref(), |el, error| {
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
            .into_any_element(),
    )
}

fn render_basic_panel(
    theme: &KunTheme,
    theme_choice: ThemeChoice,
    config_info: &ConfigLoadResult,
    on_set_appearance: impl Fn(AppearanceMode, &mut Window, &mut App) + Clone + 'static,
    on_set_skin: impl Fn(ThemeSkin, &mut Window, &mut App) + Clone + 'static,
) -> AnyElement {
    let follow_system_hint = if cfg!(target_os = "macos") {
        tr("选「跟随系统」时，macOS 切换浅色 / 深色模式，界面跟着变。")
    } else if cfg!(target_os = "windows") {
        tr("选「跟随系统」时，Windows 切换浅色 / 深色模式，界面跟着变。")
    } else {
        tr("选「跟随系统」时，系统切换浅色 / 深色模式，界面跟着变。")
    };

    let appearance_switcher = div()
        .rounded(px(8.0))
        .bg(theme.canvas)
        .p(px(3.0))
        .border_1()
        .border_color(theme.line_soft)
        .flex()
        .items_center()
        .gap(px(2.0))
        .children(
            [
                (AppearanceMode::Light, IconName::Sun, tr("浅色")),
                (AppearanceMode::Dark, IconName::Moon, tr("深色")),
                (AppearanceMode::System, IconName::Monitor, tr("跟随系统")),
            ]
            .into_iter()
            .map(|(mode, icon, label)| {
                let selected = theme_choice.appearance == mode;
                let cb = on_set_appearance.clone();
                div()
                    .id(SharedString::from(format!("appearance-{}", mode.as_str())))
                    .h(px(28.0))
                    .px(px(10.0))
                    .rounded(px(6.0))
                    .border_1()
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .text_xs()
                    .when(selected, |el| {
                        el.bg(theme.surface)
                            .border_color(theme.line)
                            .text_color(theme.text)
                            .font_weight(FontWeight::SEMIBOLD)
                    })
                    .when(!selected, |el| {
                        let hover_bg = theme.surface_hover;
                        let hover_fg = theme.text;
                        el.border_color(gpui_kit::transparent_black())
                            .text_color(theme.secondary_text())
                            .hover(move |h| h.bg(hover_bg).text_color(hover_fg))
                    })
                    .child(Icon::new(icon).size(px(13.0)))
                    .child(label)
                    .on_click(move |_, window, cx| cb(mode, window, cx))
            }),
        );

    let theme_card = div()
        .rounded(px(10.0))
        .bg(theme.surface)
        .border_1()
        .border_color(theme.line)
        .overflow_hidden()
        .flex()
        .flex_col()
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .p(px(16.0))
                .border_b_1()
                .border_color(theme.line_soft)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(3.0))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text)
                                .child(tr("应用外观")),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.secondary_text())
                                .child(follow_system_hint),
                        ),
                )
                .child(appearance_switcher),
        )
        .child(render_skin_section(
            tr("浅色皮肤"),
            &ThemeSkin::LIGHT,
            theme_choice.light_skin,
            true,
            theme,
            on_set_skin.clone(),
        ))
        .child(render_skin_section(
            tr("深色皮肤"),
            &ThemeSkin::DARK,
            theme_choice.dark_skin,
            false,
            theme,
            on_set_skin,
        ));

    div()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::BOLD)
                                .text_color(theme.text)
                                .child(tr("主题与皮肤")),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.secondary_text())
                                .child(tr("浅色和深色皮肤分别保存，随明暗模式生效。")),
                        ),
                )
                .child(theme_card),
        )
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

fn render_skin_section(
    title: &'static str,
    skins: &[ThemeSkin],
    active_skin: ThemeSkin,
    bottom_border: bool,
    theme: &KunTheme,
    on_set_skin: impl Fn(ThemeSkin, &mut Window, &mut App) + Clone + 'static,
) -> AnyElement {
    div()
        .p(px(16.0))
        .when(bottom_border, |el| {
            el.border_b_1().border_color(theme.line_soft)
        })
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.text)
                .child(title),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(10.0))
                .children(skins.iter().copied().map(|skin| {
                    let selected = skin == active_skin;
                    let cb = on_set_skin.clone();
                    render_skin_card(skin, selected, theme, move |window, cx| {
                        cb(skin, window, cx)
                    })
                })),
        )
        .into_any_element()
}

fn render_skin_card(
    skin: ThemeSkin,
    selected: bool,
    theme: &KunTheme,
    on_select: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    let preview = skin.preview();
    let hover_bg = theme.surface_hover;
    div()
        .id(SharedString::from(format!("skin-card-{}", skin.id())))
        .w(px(150.0))
        .p(px(8.0))
        .rounded(px(8.0))
        .border_1()
        .cursor_pointer()
        .flex()
        .flex_col()
        .gap(px(7.0))
        .when(selected, |el| {
            el.bg(theme.primary_soft).border_color(theme.primary)
        })
        .when(!selected, |el| {
            el.bg(theme.surface)
                .border_color(theme.line)
                .hover(move |h| h.bg(hover_bg))
        })
        .child(
            div()
                .h(px(54.0))
                .w_full()
                .rounded(px(6.0))
                .overflow_hidden()
                .border_1()
                .border_color(preview.line)
                .flex()
                .child(
                    div()
                        .w(px(28.0))
                        .h_full()
                        .flex_shrink_0()
                        .bg(preview.sidebar)
                        .border_r_1()
                        .border_color(preview.line)
                        .p(px(5.0))
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            div()
                                .w(px(16.0))
                                .h(px(4.0))
                                .rounded(px(2.0))
                                .bg(preview.primary),
                        )
                        .child(
                            div()
                                .w(px(12.0))
                                .h(px(3.0))
                                .rounded(px(1.5))
                                .bg(preview.muted.opacity(0.65)),
                        )
                        .child(
                            div()
                                .w(px(14.0))
                                .h(px(3.0))
                                .rounded(px(1.5))
                                .bg(preview.muted.opacity(0.45)),
                        ),
                )
                .child(
                    div()
                        .flex_1()
                        .h_full()
                        .min_w_0()
                        .bg(preview.canvas)
                        .p(px(6.0))
                        .flex()
                        .flex_col()
                        .justify_between()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .w(px(68.0))
                                        .h(px(4.0))
                                        .rounded(px(2.0))
                                        .bg(preview.text.opacity(0.85)),
                                )
                                .child(
                                    div()
                                        .w(px(84.0))
                                        .h(px(3.0))
                                        .rounded(px(1.5))
                                        .bg(preview.muted.opacity(0.75)),
                                ),
                        )
                        .child(
                            div().flex().items_center().gap(px(4.0)).children(
                                preview
                                    .dots
                                    .into_iter()
                                    .map(|dot| div().size(px(6.0)).rounded_full().bg(dot)),
                            ),
                        ),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .text_xs()
                        .font_weight(if selected {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .text_color(if selected {
                            theme.accent_text()
                        } else {
                            theme.text
                        })
                        .child(tr(skin.label())),
                )
                .when(selected, |el| {
                    el.child(
                        Icon::new(IconName::Check)
                            .size(px(12.0))
                            .flex_shrink_0()
                            .text_color(theme.accent_text()),
                    )
                }),
        )
        .on_click(move |_, window, cx| on_select(window, cx))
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
    app: WeakEntity<KunTerminalApp>,
) -> AnyElement {
    let mode = if daemon_running {
        tr("当前运行模式：独立会话服务")
    } else {
        tr("当前运行模式：进程内会话")
    };
    let restart_pending = config_info.state.settings.background_session_service != daemon_running;
    let row = |label: &'static str, value: String| {
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(6.))
            .child(div().text_color(theme.secondary_text()).child(label))
            .child(div().min_w_0().child(value))
    };
    setting_card(
        theme,
        "运行信息",
        div()
            .flex()
            .flex_col()
            .gap(px(9.))
            .text_xs()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .child(div().size(px(6.)).rounded_full().bg(if restart_pending {
                        theme.warning
                    } else {
                        theme.accent_text()
                    }))
                    .child(mode)
                    .when(restart_pending, |el| {
                        el.child(
                            div()
                                .text_color(theme.warning_text())
                                .child(tr("配置已更改，重启应用后生效")),
                        )
                    }),
            )
            .child(div().h(px(1.)).bg(theme.line_soft))
            .child(row(
                tr("UI 框架"),
                "GPUI (gpui-kit 1.0.0 / gpui 0.3.0)".into(),
            ))
            .child(row(
                tr("终端引擎"),
                "alacritty_terminal 0.26.0 + portable-pty 0.9.0".into(),
            ))
            .child(row(
                tr("连接数"),
                config_info.state.connections.len().to_string(),
            ))
            .child(row(
                tr("已识别旧配置命令数"),
                config_info.state.commands.commands.len().to_string(),
            ))
            .child(div().h(px(1.)).bg(theme.line_soft))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(3.))
                            .min_w_0()
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(tr("交互式功能导览")),
                            )
                            .child(
                                div()
                                    .text_color(theme.secondary_text())
                                    .child(tr("在浏览器中交互体验终端、SFTP、AI 与 MCP 完整工作流")),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                compact_button("settings-open-guide", tr("打开交互式功能导览"))
                                    .icon(IconName::Info)
                                    .on_click({
                                        let app = app.clone();
                                        move |_, _, cx| {
                                            let _ = app.update(cx, |app, cx| {
                                                app.open_interactive_guide(cx);
                                            });
                                        }
                                    }),
                            )
                            .child(
                                compact_button("settings-open-website", tr("访问官网"))
                                    .icon(IconName::Link)
                                    .on_click(move |_, _, cx| {
                                        let _ = app.update(cx, |app, cx| {
                                            app.open_website(cx);
                                        });
                                    }),
                            ),
                    ),
            )
            .into_any_element(),
    )
}

fn font_licenses(
    theme: &KunTheme,
    expanded: Option<usize>,
    app: WeakEntity<KunTerminalApp>,
) -> AnyElement {
    let mut list = Accordion::new("font-licenses")
        .small()
        .on_toggle_click(move |opened, _, cx| {
            let _ = app.update(cx, |app, cx| {
                app.show_font_license(opened.first().copied(), cx);
            });
        });
    for (index, font) in crate::terminal_fonts::BUNDLED.iter().enumerate() {
        list = list.item(|row| {
            row.title(format!("{}  ·  {}", font.family, font.version))
                .open(expanded == Some(index))
                .child(
                    div()
                        .w_full()
                        .text_xs()
                        .text_color(theme.muted_strong)
                        .child(font.license),
                )
        });
    }
    setting_card(theme, "内置字体许可", list.into_any_element())
}
