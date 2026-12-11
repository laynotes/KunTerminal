pub(crate) mod ai_settings;
pub(crate) mod connections;
pub(crate) mod ide;
pub(crate) mod preferences;
pub(crate) mod sftp;

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use gpui_kit::assets::IconName;
use gpui_kit::component::notification::NotificationType;
use gpui_kit::component::{
    Icon, Theme as ComponentTheme, ThemeMode as ComponentThemeMode, WindowExt,
};
use gpui_kit::{
    AnyElement, App, Context, Entity, SharedString, Window, WindowControlArea, div, prelude::*, px,
};
use kun_core::{ConfigLoadResult, ConfigStore, SessionBackend};

use self::connections::ConnectionUi;
use self::sftp::SftpUi;
use crate::terminal_workspace::TerminalWorkspace;
use crate::theme::{KunTheme, ThemeMode};
use crate::views::connections::{render_connection_modal, render_connections_view};
use crate::persistence::{DesktopRuntime, SavedBounds, SavedWindow};
use crate::views::ide::render_ide_view;
use crate::views::settings::{SettingsTab, render_settings_view};
use self::preferences::PreferenceInputs;
use crate::views::sftp::{render_file_operation, render_sftp_view, render_transfer_conflict};

pub(crate) const SIDEBAR_WIDTH: f32 = 56.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MainTab {
    Connections,
    Terminal,
    Sftp,
    Ide,
    Settings,
}

#[derive(Clone)]
struct ConsoleLog {
    time: String,
    level: String,
    message: String,
}

pub(crate) struct Feedback {
    pub success: bool,
    pub message: String,
}

pub struct KunTerminalApp {
    current_tab: MainTab,
    settings_tab: SettingsTab,
    theme_mode: ThemeMode,
    config_store: ConfigStore,
    config_info: ConfigLoadResult,
    preferences: PreferenceInputs,
    ai_settings: ai_settings::AiSettingsUi,
    connection_ui: ConnectionUi,
    sftp: SftpUi,
    ide: ide::IdeState,
    backend: Arc<dyn SessionBackend>,
    terminal_workspace: Entity<TerminalWorkspace>,
    console_expanded: bool,
    logs: Vec<ConsoleLog>,
    layout_id: String,
    window_id: gpui_kit::WindowId,
    layout_bounds: SavedBounds,
    layout_ready: bool,
    pending_layout_save: Option<gpui_kit::Task<()>>,
}

impl KunTerminalApp {
    pub fn new(initial_connection: Option<String>, saved: Option<SavedWindow>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let config_store = ConfigStore::default_store();
        let config_info = config_store.load_readonly();
        crate::i18n::set_language(&config_info.state.settings.language);
        let initial_theme = ThemeMode::from_str_or_dark(&config_info.state.settings.theme);
        let initial_font_size = config_info.state.settings.terminal_font_size as f32;
        let commands_state = config_info.state.commands.clone();

        sync_component_theme(initial_theme, Some(window), cx);

        let backend = cx.global::<DesktopRuntime>().backend.clone();
        let startup_error = cx.global::<DesktopRuntime>().startup_error.clone();
        let layout_id = saved.as_ref().map(|layout| layout.id.clone()).unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let layout_bounds = saved_bounds(window);
        let window_id = window.window_handle().window_id();
        let app_weak = cx.entity().downgrade();
        let init_app = app_weak.clone();

        let terminal_workspace = cx.new(|cx| {
            let mut ws = TerminalWorkspace::new(
                Arc::clone(&backend),
                initial_theme,
                initial_font_size,
                commands_state,
                app_weak.clone(),
                window,
                cx,
            );
            ws.set_on_log(move |level, msg, cx| {
                let app_weak = app_weak.clone();
                let level = level.to_string();
                let msg = msg.to_string();
                cx.defer(move |cx| {
                    if let Some(app) = app_weak.upgrade() {
                        app.update(cx, |this, cx| this.push_log(&level, &msg, cx));
                    }
                });
            });
            ws.set_font_family(&config_info.state.settings.terminal_font_family, cx);
            ws
        });
        cx.observe(&terminal_workspace, |app, _, cx| {
            app.record_layout(cx);
            cx.notify();
        }).detach();
        cx.observe_window_bounds(window, |app, window, cx| {
            app.layout_bounds = saved_bounds(window);
            app.record_layout(cx);
        }).detach();

        let mut logs = vec![ConsoleLog {
            time: formatted_hms(),
            level: "info".to_string(),
            message: if backend.is_daemon() { "KunTerminal 会话服务已连接" } else { "KunTerminal 核心已启动（同进程模式）" }.into(),
        }];
        if let Some(error) = startup_error {
            logs.push(ConsoleLog { time: formatted_hms(), level: "warning".into(), message: error });
        }
        if config_info.loaded_from_disk {
            logs.push(ConsoleLog {
                time: formatted_hms(),
                level: "success".to_string(),
                message: format!(
                    "已加载配置 {}（{} 个连接）",
                    config_info.path.display(),
                    config_info.state.connections.len()
                ),
            });
        } else if let Some(warn) = &config_info.warning {
            logs.push(ConsoleLog {
                time: formatted_hms(),
                level: "warning".to_string(),
                message: warn.clone(),
            });
        }

        let ws_init = terminal_workspace.clone();
        window.defer(cx, move |window, cx| {
            if let Some(layout) = saved {
                ws_init.update(cx, |ws, cx| ws.restore(layout, window, cx));
            } else if let Some(id) = initial_connection {
                let _ = init_app.update(cx, |app, cx| app.duplicate_terminal(&id, window, cx));
            } else {
                ws_init.update(cx, |ws, cx| {
                    if ws.tab_count() == 0 {
                        ws.open_new_local_tab(window, cx);
                    }
                });
            }
            let _ = init_app.update(cx, |app, cx| {
                app.layout_ready = true;
                app.record_layout(cx);
            });
        });

        Self {
            current_tab: MainTab::Terminal,
            settings_tab: SettingsTab::Basic,
            theme_mode: initial_theme,
            config_store,
            ai_settings: ai_settings::AiSettingsUi::new(&config_info.state.settings.ai, window, cx),
            preferences: PreferenceInputs::new(&config_info.state.settings, window, cx),
            config_info,
            connection_ui: ConnectionUi::new(window, cx),
            sftp: SftpUi::new(window, cx),
            ide: ide::IdeState::new(window, cx),
            backend,
            terminal_workspace,
            console_expanded: false,
            logs,
            layout_id, window_id, layout_bounds, layout_ready: false, pending_layout_save: None,
        }
    }

    fn record_layout(&mut self, cx: &mut Context<Self>) {
        if !self.layout_ready { return; }
        let state = self.terminal_workspace.read(cx).layout(self.layout_id.clone(), self.layout_bounds);
        if cx.global_mut::<DesktopRuntime>().record(self.window_id, state) {
            self.pending_layout_save = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(std::time::Duration::from_millis(500)).await;
                let _ = this.update(cx, |app, cx| {
                    if let Err(err) = cx.global_mut::<DesktopRuntime>().flush() {
                        app.push_log("warning", &format!("保存窗口布局失败。{err}"), cx);
                    }
                });
            }));
        }
    }

    fn push_log(&mut self, level: &str, message: &str, cx: &mut Context<Self>) {
        self.logs.push(ConsoleLog {
            time: formatted_hms(),
            level: level.to_string(),
            message: message.to_string(),
        });
        if self.logs.len() > 200 {
            self.logs.drain(0..50);
        }
        cx.notify();
    }

    fn set_theme_mode(&mut self, mode: ThemeMode, window: &mut Window, cx: &mut Context<Self>) {
        if self.theme_mode == mode {
            return;
        }
        if let Err(err) = self.config_store.save_theme(mode.as_str()) {
            let message = format!("保存主题失败。{err}");
            self.push_log("warning", &message, cx);
            window.push_notification((NotificationType::Error, message), cx);
            return;
        }
        self.config_info.state.settings.theme = mode.as_str().into();
        self.config_info.loaded_from_disk = true;
        self.config_info.warning = None;
        self.theme_mode = mode;
        sync_component_theme(mode, Some(window), cx);
        self.terminal_workspace.update(cx, |ws, cx| {
            ws.set_theme_mode(mode, cx);
        });
        self.push_log(
            "info",
            match mode {
                ThemeMode::Dark => "已切换为深色主题 (Dark)",
                ThemeMode::Light => "已切换为浅色主题 (Light)",
            },
            cx,
        );
        cx.notify();
    }

    fn switch_tab(&mut self, tab: MainTab, window: &mut Window, cx: &mut Context<Self>) {
        self.current_tab = tab;
        if tab == MainTab::Terminal {
            self.terminal_workspace.update(cx, |ws, cx| {
                ws.refresh_ai_controls();
                ws.focus_active_terminal(window, cx);
            });
        }
        if tab == MainTab::Sftp {
            self.open_sftp_page(window, cx);
        }
        cx.notify();
    }

    pub(crate) fn open_ai_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings_tab = SettingsTab::Ai;
        self.ai_settings.show_provider = true;
        self.switch_tab(MainTab::Settings, window, cx);
    }

    fn render_titlebar(&self, window: &Window, theme: &KunTheme) -> Option<AnyElement> {
        if !cfg!(target_os = "macos") || window.is_fullscreen() {
            return None;
        }
        Some(
            div()
                .h(px(38.0))
                .w_full()
                .flex_shrink_0()
                .bg(theme.canvas)
                .border_b_1()
                .border_color(theme.line)
                .window_control_area(WindowControlArea::Drag)
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(theme.muted_strong)
                                .child("KunTerminal"),
                        )
                        .child(
                            div()
                                .px(px(6.0))
                                .py(px(1.0))
                                .rounded(px(4.0))
                                .bg(theme.primary_soft)
                                .text_color(theme.primary)
                                .text_xs()
                                .font_weight(gpui_kit::FontWeight::BOLD)
                                .child("Rust · GPUI"),
                        ),
                )
                .into_any_element(),
        )
    }

    fn render_sidebar(&self, theme: &KunTheme, cx: &mut Context<Self>) -> impl IntoElement {
        let active_sessions = self.terminal_workspace.read(cx).tab_count();
        let nav_items = [
            (MainTab::Connections, IconName::Server, crate::i18n::tr("连接管理"), false),
            (
                MainTab::Terminal,
                IconName::Terminal,
                crate::i18n::tr("终端工作台"),
                active_sessions > 0,
            ),
            (
                MainTab::Sftp,
                IconName::ArrowLeftRight,
                crate::i18n::tr("SFTP 文件管理"),
                false,
            ),
            (MainTab::Ide, IconName::Code, "Cloud IDE", false),
            (MainTab::Settings, IconName::Settings, crate::i18n::tr("系统设置"), false),
        ];

        div()
            .w(px(SIDEBAR_WIDTH))
            .h_full()
            .flex_shrink_0()
            .py(px(12.0))
            .bg(theme.sidebar)
            .border_r_1()
            .border_color(theme.line)
            .flex()
            .flex_col()
            .items_center()
            .justify_between()
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(16.0))
                    .children(nav_items.into_iter().enumerate().map(
                        |(idx, (tab, icon, _label, show_badge))| {
                            let is_active = self.current_tab == tab;
                            div()
                                .id(SharedString::from(format!("sidebar-nav-{idx}")))
                                .relative()
                                .size(px(40.0))
                                .rounded(px(8.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .when(is_active, |el| {
                                    el.bg(theme.primary).text_color(theme.text_inverse)
                                })
                                .when(!is_active, |el| {
                                    el.text_color(theme.muted).hover(|h| {
                                        h.bg(theme.surface_hover).text_color(theme.primary)
                                    })
                                })
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.switch_tab(tab, window, cx);
                                }))
                                .child(Icon::new(icon).size(px(20.0)))
                                .when(show_badge, |el| {
                                    el.child(
                                        div()
                                            .absolute()
                                            .top(px(6.0))
                                            .right(px(6.0))
                                            .size(px(7.0))
                                            .rounded_full()
                                            .bg(if is_active {
                                                theme.text_inverse
                                            } else {
                                                theme.primary
                                            }),
                                    )
                                })
                        },
                    )),
            )
            .child(
                div()
                    .id("sidebar-theme-toggle-btn")
                    .size(px(40.0))
                    .rounded(px(8.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_color(theme.muted)
                    .hover(|h| h.bg(theme.surface_hover).text_color(theme.warning))
                    .on_click(cx.listener(|this, _, window, cx| {
                        let next = this.theme_mode.toggled();
                        this.set_theme_mode(next, window, cx);
                    }))
                    .child(
                        Icon::new(match self.theme_mode {
                            ThemeMode::Dark => IconName::Sun,
                            ThemeMode::Light => IconName::Moon,
                        })
                        .size(px(20.0)),
                    ),
            )
    }

    fn render_console_footer(&self, theme: &KunTheme, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .w_full()
            .flex_shrink_0()
            .h(px(if self.console_expanded { 220.0 } else { 36.0 }))
            .bg(theme.surface)
            .border_t_1()
            .border_color(theme.line)
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                div()
                    .id("console-footer-header")
                    .h(px(36.0))
                    .px(px(16.0))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_between()
                    .cursor_pointer()
                    .when(self.console_expanded, |el| {
                        el.border_b_1().border_color(theme.line)
                    })
                    .hover(|h| h.bg(theme.surface_hover))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.console_expanded = !this.console_expanded;
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(div().size(px(7.0)).rounded_full().bg(theme.primary))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui_kit::FontWeight::BOLD)
                                    .text_color(theme.muted)
                                    .child(format!("通信监视控制台 ({})", self.logs.len())),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.0))
                            .text_xs()
                            .text_color(theme.muted)
                            .child(
                                div()
                                    .id("console-clear-btn")
                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    .hover(|h| h.text_color(theme.danger))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.logs.clear();
                                        cx.notify();
                                    }))
                                    .child(crate::i18n::tr("清空")),
                            )
                            .child(if self.console_expanded {
                                crate::i18n::tr("▼ 收起")
                            } else {
                                crate::i18n::tr("▲ 展开")
                            }),
                    ),
            )
            .when(self.console_expanded, |el| {
                el.child(
                    div()
                        .flex_1()
                        .p(px(12.0))
                        .bg(theme.canvas)
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .overflow_hidden()
                        .children(self.logs.iter().rev().take(12).rev().map(|log| {
                            let level_color = match log.level.as_str() {
                                "success" => theme.success,
                                "warning" => theme.warning,
                                "danger" => theme.danger,
                                _ => theme.primary,
                            };
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .text_xs()
                                .child(
                                    div()
                                        .text_color(theme.muted)
                                        .child(format!("[{}]", log.time)),
                                )
                                .child(
                                    div()
                                        .font_weight(gpui_kit::FontWeight::BOLD)
                                        .text_color(level_color)
                                        .child(format!("[{}]", log.level.to_ascii_uppercase())),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .truncate()
                                        .text_color(theme.text)
                                        .child(log.message.clone()),
                                )
                        })),
                )
            })
    }
}

fn sync_component_theme(mode: ThemeMode, window: Option<&mut Window>, cx: &mut App) {
    let comp_mode = match mode {
        ThemeMode::Dark => ComponentThemeMode::Dark,
        ThemeMode::Light => ComponentThemeMode::Light,
    };
    ComponentTheme::change(comp_mode, window, cx);
    let palette = KunTheme::for_mode(mode);
    ComponentTheme::update(cx, |theme| {
        let colors = &mut theme.colors;
        colors.background = palette.surface;
        colors.foreground = palette.text;
        colors.muted = palette.muted_soft;
        colors.muted_foreground = palette.secondary_text();
        colors.border = palette.line;
        colors.popover = palette.surface;
        colors.popover_foreground = palette.text;
        colors.accent = palette.surface_hover;
        colors.accent_foreground = palette.text;
        colors.list_hover = palette.surface_hover;
        colors.list_active = palette.primary_soft;
        colors.list_active_border = palette.primary;
        colors.input = palette.line;
        colors.ring = palette.primary;
        colors.caret = palette.accent_text();
        colors.selection = palette.primary_soft;
        colors.scrollbar_thumb = palette.muted.opacity(0.65);
        colors.scrollbar_thumb_hover = palette.secondary_text();

        colors.primary = palette.primary;
        colors.primary_foreground = palette.text_inverse;
        colors.primary_hover = palette.primary_hover;
        colors.primary_active = palette.primary;
        colors.button_primary = colors.primary;
        colors.button_primary_foreground = colors.primary_foreground;
        colors.button_primary_hover = colors.primary_hover;
        colors.button_primary_active = colors.primary_active;
        colors.button = palette.surface;
        colors.button_foreground = palette.text;
        colors.button_hover = palette.surface_hover;
        colors.button_active = palette.primary_soft;
        colors.danger = palette.error_text();
        colors.danger_foreground = palette.danger_foreground();
        colors.danger_hover = palette.danger_hover;
        colors.danger_active = colors.danger;
        colors.button_danger = colors.danger;
        colors.button_danger_foreground = colors.danger_foreground;
        colors.button_danger_hover = colors.danger_hover;
        colors.button_danger_active = colors.danger_active;
    });
}

fn formatted_hms() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let day_secs = secs % 86_400;
    let h = day_secs / 3_600;
    let m = (day_secs % 3_600) / 60;
    let s = day_secs % 60;
    format!("{h:02}:{m:02}:{s:02}")
}

impl Render for KunTerminalApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = KunTheme::for_mode(self.theme_mode);
        let show_console =
            self.current_tab != MainTab::Terminal && self.current_tab != MainTab::Ide;

        let main_content: AnyElement = match self.current_tab {
            MainTab::Terminal => self.terminal_workspace.clone().into_any_element(),
            MainTab::Connections => render_connections_view(
                &self.config_info.state.connections,
                &self.active_connection_ids(),
                &self.connection_ui,
                &theme,
                cx,
            ),
            MainTab::Sftp => render_sftp_view(
                &self.config_info.state.connections,
                &self.sftp,
                self.connection_ui.progress.is_some(),
                &theme,
                window.viewport_size().width,
                cx,
            ),
            MainTab::Ide => render_ide_view(&self.ide, &self.config_info.state.connections, &theme, cx),
            MainTab::Settings => {
                let font_size = self.terminal_workspace.read(cx).font_size();
                let app_for_tab = cx.entity().downgrade();
                let app_for_theme = cx.entity().downgrade();
                let app_for_font = cx.entity().downgrade();
                render_settings_view(
                    self.settings_tab,
                    &theme,
                    font_size,
                    &self.config_info,
                    self.backend.is_daemon(),
                    &self.preferences,
                    &self.ai_settings,
                    cx.weak_entity(),
                    cx,
                    move |tab, _, cx| {
                        if let Some(app) = app_for_tab.upgrade() {
                            app.update(cx, |this, cx| {
                                this.settings_tab = tab;
                                cx.notify();
                            });
                        }
                    },
                    move |mode, window, cx| {
                        if let Some(app) = app_for_theme.upgrade() {
                            app.update(cx, |this, cx| {
                                this.set_theme_mode(mode, window, cx);
                            });
                        }
                    },
                    move |next_size, _, cx| {
                        if let Some(app) = app_for_font.upgrade() {
                            app.update(cx, |this, cx| {
                                this.set_terminal_font_size(next_size, cx);
                            });
                        }
                    },
                )
            }
        };

        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.canvas)
            .text_color(theme.text)
            .overflow_hidden()
            .children(self.render_titlebar(window, &theme))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_row()
                    .overflow_hidden()
                    .child(self.render_sidebar(&theme, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .overflow_hidden()
                            .child(
                                div()
                                    .flex_1()
                                    .min_h_0()
                                    .overflow_hidden()
                                    .child(main_content),
                            )
                            .when(show_console, |el| {
                                el.child(self.render_console_footer(&theme, cx))
                            }),
                    ),
            )
            .when(
                self.current_tab == MainTab::Sftp
                    && self.connection_ui.editor.is_none()
                    && self.connection_ui.confirmation.is_none(),
                |el| el.children(render_transfer_conflict(&self.sftp, &theme, cx)),
            )
            .children(render_connection_modal(&self.connection_ui, &theme, cx))
            .when(self.current_tab == MainTab::Sftp, |el| {
                el.children(render_file_operation(&self.sftp, &theme, cx))
            })
    }
}

fn saved_bounds(window: &Window) -> SavedBounds {
    let bounds = window.bounds();
    SavedBounds {
        x: bounds.origin.x.into(), y: bounds.origin.y.into(),
        width: bounds.size.width.into(), height: bounds.size.height.into(),
    }
}
