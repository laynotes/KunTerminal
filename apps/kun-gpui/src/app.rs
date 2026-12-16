pub(crate) mod ai_settings;
pub(crate) mod connections;
pub(crate) mod ide;
pub(crate) mod preferences;
pub(crate) mod sftp;

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui_kit::assets::IconName;
use gpui_kit::base::motion;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::notification::NotificationType;
use gpui_kit::component::{
    ActiveTheme, Icon, Selectable, Sizable, Theme as ComponentTheme,
    ThemeMode as ComponentThemeMode, WindowExt,
};
use gpui_kit::{
    AnyElement, App, Context, Entity, SharedString, Window, WindowControlArea, div, prelude::*, px,
};
use kun_core::{ConfigLoadResult, ConfigStore, SessionBackend};

use self::connections::{ConnectedProfiles, ConnectionUi};
use self::sftp::SftpUi;
use crate::terminal_workspace::TerminalWorkspace;
use crate::i18n::{Message, tr};
use crate::theme::{KunTheme, ThemeMode};
use crate::views::connections::{render_connection_modal, render_connections_view};
use crate::views::controls::{icon_button, micro_button, toolbar_icon};
use crate::persistence::{DesktopRuntime, SavedBounds, SavedWindow};
use crate::views::ide::render_ide_view;
use crate::views::settings::{SettingsTab, render_settings_view};
use self::preferences::PreferenceInputs;
use crate::views::sftp::{render_file_operation, render_sftp_view, render_transfer_conflict};

pub(crate) const SIDEBAR_WIDTH: f32 = 56.0;

struct Appearance {
    mode: ThemeMode,
    animate: bool,
    saved: ThemeMode,
    revision: u64,
    pending: Option<gpui_kit::Task<()>>,
}

impl gpui_kit::Global for Appearance {}

impl Appearance {
    fn apply_motion(enabled: bool, cx: &mut App) {
        use gpui_kit::base::{ReduceMotionPreference, set_reduce_motion_preference};
        let preference = if enabled {
            ReduceMotionPreference::System
        } else {
            ReduceMotionPreference::Reduce
        };
        set_reduce_motion_preference(preference, cx);
    }

    fn init(mode: ThemeMode, animate: bool, cx: &mut App) -> ThemeMode {
        if let Some(appearance) = cx.try_global::<Self>() {
            return appearance.mode;
        }
        Self::apply_motion(animate, cx);
        cx.set_global(Self {
            mode,
            animate,
            saved: mode,
            revision: 0,
            pending: None,
        });
        cx.on_app_quit(|cx| {
            let save = cx.global_mut::<Self>().pending.take();
            async move {
                if let Some(save) = save {
                    save.await;
                }
            }
        })
        .detach();
        mode
    }
}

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
    message: Message,
}

pub(crate) struct Feedback {
    pub success: bool,
    pub message: Message,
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
        let mut config_info = config_store.load_readonly();
        if let Some(language) = cx.try_global::<crate::i18n::Language>() {
            config_info.state.settings.language = language.0.into();
        } else {
            crate::i18n::set_language(&config_info.state.settings.language, cx);
        }
        cx.observe_global::<crate::i18n::Language>(|app, cx| {
            app.config_info.state.settings.language = cx.global::<crate::i18n::Language>().0.into();
            cx.notify();
        }).detach();
        let initial_theme = Appearance::init(
            ThemeMode::from_str_or_dark(&config_info.state.settings.theme),
            config_info.state.settings.enable_animate,
            cx,
        );
        let initial_font_size = config_info.state.settings.terminal_font_size as f32;
        let commands_state = config_info.state.commands.clone();

        ai_settings::AiProviders::init(&config_info, cx);
        if !cx.has_global::<ConnectedProfiles>() {
            cx.set_global(ConnectedProfiles::default());
            ConnectedProfiles::refresh(cx);
        }
        cx.observe_global::<ConnectedProfiles>(|app, cx| {
            if app.current_tab == MainTab::Connections {
                cx.notify();
            }
        })
        .detach();
        cx.observe_global_in::<ai_settings::AiProviders>(window, Self::sync_ai_provider)
            .detach();
        cx.observe_global::<Appearance>(|app, cx| {
            let mode = cx.global::<Appearance>().mode;
            let animate = cx.global::<Appearance>().animate;
            if app.config_info.state.settings.enable_animate != animate {
                app.config_info.state.settings.enable_animate = animate;
                cx.notify();
            }
            if app.theme_mode != mode {
                app.theme_mode = mode;
                app.config_info.state.settings.theme = mode.as_str().into();
                app.terminal_workspace
                    .update(cx, |ws, cx| ws.set_theme_mode(mode, cx));
                if let Some(terminal) = &app.ide.terminal {
                    terminal.update(cx, |view, cx| view.set_theme_mode(mode, cx));
                }
                cx.notify();
            }
        })
        .detach();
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
                cx.defer(move |cx| {
                    if let Some(app) = app_weak.upgrade() {
                        app.update(cx, |this, cx| this.push_log(&level, msg, cx));
                    }
                });
            });
            ws.set_font_family(&config_info.state.settings.terminal_font_family, cx);
            ws
        });
        cx.observe_in(&terminal_workspace, window, |app, _, window, cx| {
            app.record_layout(cx);
            app.present_ssh_confirmation(window, cx);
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
            logs.push(ConsoleLog { time: formatted_hms(), level: "warning".into(), message: error.into() });
        }
        if config_info.loaded_from_disk {
            logs.push(ConsoleLog {
                time: formatted_hms(),
                level: "success".to_string(),
                message: Message::LoadedConfig(
                    config_info.path.display().to_string(),
                    config_info.state.connections.len(),
                ),
            });
        } else if let Some(warn) = &config_info.warning {
            logs.push(ConsoleLog {
                time: formatted_hms(),
                level: "warning".to_string(),
                message: warn.clone().into(),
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
                        app.push_log("warning", Message::Failure("保存窗口布局失败。", err.to_string()), cx);
                    }
                });
            }));
        }
    }

    fn push_log(&mut self, level: &str, message: impl Into<Message>, cx: &mut Context<Self>) {
        self.logs.push(ConsoleLog {
            time: formatted_hms(),
            level: level.to_string(),
            message: message.into(),
        });
        if self.logs.len() > 200 {
            self.logs.drain(0..50);
        }
        cx.notify();
    }

    fn set_theme_mode(&mut self, mode: ThemeMode, window: &mut Window, cx: &mut Context<Self>) {
        let appearance = cx.global_mut::<Appearance>();
        if appearance.mode == mode {
            return;
        }
        appearance.mode = mode;
        appearance.revision += 1;
        let revision = appearance.revision;
        let previous = appearance.pending.take();
        let store = self.config_store.clone();
        sync_component_theme(mode, Some(window), cx);
        // Serialize writes across windows. Only the latest choice may roll back the UI.
        let save = cx.spawn_in(window, async move |this, cx| {
            if let Some(previous) = previous {
                previous.await;
            }
            let result = cx
                .background_executor()
                .spawn(async move { store.save_theme(mode.as_str()) })
                .await;
            let rollback = gpui_kit::AsyncApp::update_global::<Appearance, _>(cx, |state, _| {
                if result.is_ok() {
                    state.saved = mode;
                } else if state.revision == revision {
                    state.mode = state.saved;
                    return Some(state.mode);
                }
                None
            });
            if let Some(mode) = rollback {
                gpui_kit::AsyncApp::update(cx, |cx| sync_component_theme(mode, None, cx));
            }
            let _ = this.update_in(cx, |app, window, cx| {
                match result {
                    Ok(()) => {
                        app.config_info.loaded_from_disk = true;
                        app.config_info.warning = None;
                    }
                    Err(err) if rollback.is_some() => {
                        let message = Message::Failure("保存主题失败。", err.to_string());
                        window.push_notification((NotificationType::Error, message.text()), cx);
                        app.push_log("warning", message, cx);
                    }
                    Err(_) => {}
                }
                cx.notify();
            });
        });
        cx.global_mut::<Appearance>().pending = Some(save);
        self.push_log(
            "info",
            match mode {
                ThemeMode::Dark => "已切换为深色主题",
                ThemeMode::Light => "已切换为浅色主题",
            },
            cx,
        );
        cx.notify();
    }

    fn switch_tab(&mut self, tab: MainTab, window: &mut Window, cx: &mut Context<Self>) {
        self.current_tab = tab;
        if tab == MainTab::Connections {
            ConnectedProfiles::refresh(cx);
        }
        if tab == MainTab::Terminal {
            self.terminal_workspace.update(cx, |ws, cx| {
                ws.focus_active_terminal(window, cx);
            });
            self.present_ssh_confirmation(window, cx);
        }
        if tab == MainTab::Sftp {
            self.open_sftp_page(window, cx);
        }
        cx.notify();
    }

    pub(crate) fn open_ai_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings_tab = SettingsTab::Ai;
        self.ai_settings.show_provider = true;
        self.reload_ai_provider_form(window, cx);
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
                .text_xs()
                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                .text_color(theme.secondary_text())
                .child("KunTerminal")
                .into_any_element(),
        )
    }

    fn render_sidebar(
        &self,
        theme: &KunTheme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let active_sessions = self.terminal_workspace.read(cx).tab_count();
        let active_idx = match self.current_tab {
            MainTab::Connections => 0,
            MainTab::Terminal => 1,
            MainTab::Sftp => 2,
            MainTab::Ide => 3,
            MainTab::Settings => 4,
        };
        let (indicator_duration, indicator_easing) = {
            let motion = cx.theme().motion_tokens();
            (motion.duration_normal, motion.easing_move.clone())
        };
        let indicator_y = motion::transition(
            "sidebar-nav-indicator",
            px(active_idx as f32 * 56.0 + 10.0),
            motion::Transition::new(indicator_duration).easing(indicator_easing),
            window,
            cx,
        );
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
                    .relative()
                    .w_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(16.0))
                    .child(
                        div()
                            .absolute()
                            .left(px(0.0))
                            .top(indicator_y)
                            .w(px(3.0))
                            .h(px(20.0))
                            .rounded_r(px(3.0))
                            .bg(theme.primary),
                    )
                    .children(nav_items.into_iter().enumerate().map(
                        |(idx, (tab, icon, label, show_badge))| {
                            let is_active = self.current_tab == tab;
                            div()
                                .relative()
                                .child(
                                    toolbar_icon(
                                        icon_button(
                                            SharedString::from(format!("sidebar-nav-{idx}")),
                                            icon,
                                            label,
                                        ),
                                        theme,
                                        theme.accent_text(),
                                    )
                                    .with_size(px(24.0))
                                    .w(px(40.0))
                                    .h(px(40.0))
                                    .rounded(px(8.0))
                                    .tooltip_placement(gpui_kit::component::Placement::Right)
                                    .tooltip_show_delay(Duration::from_millis(140))
                                    .selected(is_active)
                                    .when(is_active, |button| {
                                        button
                                            .bg(theme.primary_soft)
                                            .text_color(theme.accent_text())
                                    })
                                    .on_click(cx.listener(
                                        move |this, _, window, cx| {
                                            this.switch_tab(tab, window, cx);
                                        },
                                    )),
                                )
                                .when(show_badge, |el| {
                                    el.child(
                                        div()
                                            .absolute()
                                            .top(px(6.0))
                                            .right(px(6.0))
                                            .size(px(7.0))
                                            .rounded_full()
                                            .bg(theme.primary),
                                    )
                                })
                        },
                    )),
            )
            .child(
                toolbar_icon(
                    icon_button(
                        "sidebar-theme-toggle-btn",
                        match self.theme_mode {
                            ThemeMode::Dark => IconName::Sun,
                            ThemeMode::Light => IconName::Moon,
                        },
                        crate::i18n::tr(match self.theme_mode {
                            ThemeMode::Dark => "切换到浅色主题",
                            ThemeMode::Light => "切换到深色主题",
                        }),
                    ),
                    theme,
                    theme.warning_text(),
                )
                .with_size(px(24.0))
                .w(px(40.0))
                .h(px(40.0))
                .rounded(px(8.0))
                .tooltip_placement(gpui_kit::component::Placement::Right)
                .tooltip_show_delay(Duration::from_millis(140))
                .on_click(cx.listener(|this, _, window, cx| {
                    let next = this.theme_mode.toggled();
                    this.set_theme_mode(next, window, cx);
                })),
            )
    }

    fn render_console_footer(
        &self,
        theme: &KunTheme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (height_transition, rot_transition) = {
            let motion = cx.theme().motion_tokens();
            (
                motion::Transition::new(motion.duration_slow).easing(motion.easing_move.clone()),
                motion::Transition::new(motion.duration_normal).easing(motion.easing_move.clone()),
            )
        };
        let height = motion::transition(
            "console-height",
            px(if self.console_expanded { 220.0 } else { 36.0 }),
            height_transition,
            window,
            cx,
        );
        let chevron_rot = motion::transition(
            "console-chevron-rot",
            if self.console_expanded { 0.5_f32 } else { 0.0_f32 },
            rot_transition,
            window,
            cx,
        );
        div()
            .w_full()
            .flex_shrink_0()
            .h(height)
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
                                    .child(format!("{} ({})", tr("通信监视控制台"), self.logs.len())),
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
                                micro_button("console-clear-btn", tr("清空"))
                                    .ghost()
                                    .tint(theme.danger_soft, theme.error_text())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.logs.clear();
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .child(
                                        Icon::new(IconName::ChevronUp)
                                            .size(px(13.0))
                                            .rotate(gpui_kit::percentage(chevron_rot)),
                                    )
                                    .child(if self.console_expanded {
                                        tr("收起")
                                    } else {
                                        tr("展开")
                                    }),
                            ),
                    ),
            )
            .when(height > px(36.0), |el| {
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
                                "success" => theme.success_text(),
                                "warning" => theme.warning_text(),
                                "danger" => theme.error_text(),
                                _ => theme.accent_text(),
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
                                        .child(match log.level.as_str() {
                                            "success" => tr("[成功]"),
                                            "warning" => tr("[警告]"),
                                            "danger" => tr("[错误]"),
                                            _ => tr("[信息]"),
                                        }),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .truncate()
                                        .text_color(theme.text)
                                        .child(log.message.text()),
                                )
                        })),
                )
            })
    }
}

fn apply_component_palette(theme: &mut ComponentTheme, palette: &KunTheme) {
    theme.radius = px(6.0);
    theme.radius_lg = px(10.0);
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
    colors.list = palette.surface;
    colors.list_even = palette.surface_strong;
    colors.list_head = palette.canvas;
    colors.list_hover = palette.surface_hover;
    colors.list_active = palette.primary_soft;
    colors.list_active_border = palette.primary;
    colors.list_highlight_foreground = palette.accent_text();
    colors.input = palette.line;
    colors.ring = palette.primary;
    colors.caret = palette.accent_text();
    colors.selection = palette.primary_soft;
    colors.scrollbar_thumb = palette.muted.opacity(0.65);
    colors.scrollbar_thumb_hover = palette.secondary_text();

    colors.link = palette.accent_text();
    colors.link_hover = palette.primary_hover;
    colors.link_active = palette.primary;

    colors.secondary = palette.surface;
    colors.secondary_hover = palette.surface_hover;
    colors.secondary_active = palette.primary_soft;
    colors.secondary_foreground = palette.secondary_text();
    colors.button_secondary = palette.surface;
    colors.button_secondary_hover = palette.surface_hover;
    colors.button_secondary_active = palette.primary_soft;
    colors.button_secondary_foreground = palette.text;

    colors.primary = palette.primary;
    colors.primary_foreground = palette.text_inverse;
    colors.primary_hover = palette.primary_hover;
    colors.primary_active = palette.primary;
    colors.button_primary = colors.primary;
    colors.button_primary_foreground = colors.primary_foreground;
    colors.button_primary_hover = colors.primary_hover;
    colors.button_primary_active = palette.primary.blend(gpui_kit::rgba(0x00000026).into());
    colors.button = palette.surface;
    colors.button_foreground = palette.text;
    colors.button_hover = palette.surface.blend(palette.primary.opacity(0.08));
    colors.button_active = palette.primary_soft;

    colors.info = palette.accent_text();
    colors.info_foreground = palette.text_inverse;
    colors.info_hover = palette.primary_hover;
    colors.info_active = palette.primary;
    colors.button_info = palette.primary;
    colors.button_info_foreground = palette.text_inverse;
    colors.button_info_hover = palette.primary_hover;
    colors.button_info_active = colors.button_primary_active;

    colors.success = palette.success_text();
    colors.success_foreground = palette.text_inverse;
    colors.success_hover = palette.success;
    colors.success_active = palette.success_text();
    colors.button_success = colors.success;
    colors.button_success_foreground = colors.success_foreground;
    colors.button_success_hover = colors.success_hover;
    colors.button_success_active = colors.success_active;

    colors.warning = palette.warning_text();
    colors.warning_foreground = palette.text_inverse;
    colors.warning_hover = palette.warning;
    colors.warning_active = palette.warning_text();
    colors.button_warning = colors.warning;
    colors.button_warning_foreground = colors.warning_foreground;
    colors.button_warning_hover = colors.warning_hover;
    colors.button_warning_active = colors.warning_active;

    colors.danger = palette.error_text();
    colors.danger_foreground = palette.danger_foreground();
    colors.danger_hover = palette.danger_hover;
    colors.danger_active = colors.danger;
    colors.button_danger = colors.danger;
    colors.button_danger_foreground = colors.danger_foreground;
    colors.button_danger_hover = colors.danger_hover;
    colors.button_danger_active = colors.danger.blend(gpui_kit::rgba(0x00000020).into());

    colors.table = palette.surface;
    colors.table_active = palette.primary_soft;
    colors.table_active_border = palette.primary;
    colors.table_even = palette.surface_strong;
    colors.table_head = palette.canvas;
    colors.table_head_foreground = palette.secondary_text();
    colors.table_foot = palette.canvas;
    colors.table_foot_foreground = palette.secondary_text();
    colors.table_hover = palette.surface_hover;
    colors.table_row_border = palette.line_soft;

    colors.tab_bar = palette.canvas;
    colors.tab_bar_segmented = palette.canvas;
    colors.tab_active = palette.surface;
    colors.tab_active_foreground = palette.text;
    colors.tab_foreground = palette.secondary_text();

    colors.sidebar = palette.sidebar;
    colors.sidebar_border = palette.line;
    colors.sidebar_foreground = palette.text;
    colors.sidebar_accent = palette.surface_hover;
    colors.sidebar_accent_foreground = palette.text;
    colors.sidebar_primary = palette.primary;
    colors.sidebar_primary_foreground = palette.text_inverse;

    colors.slider_bar = palette.primary;
    colors.slider_thumb = palette.surface;
    colors.progress_bar = palette.primary;
    colors.switch = palette.line;
    colors.switch_thumb = palette.surface;
    colors.drag_border = palette.primary;
    colors.drop_target = palette.primary_soft;
    colors.group_box = palette.canvas;
    colors.group_box_foreground = palette.text;
    colors.skeleton = palette.surface_strong;
    colors.overlay = palette.overlay;
    colors.window_border = palette.line;
    colors.title_bar = palette.surface;
    colors.title_bar_border = palette.line;
    colors.status_bar = palette.surface;
    colors.status_bar_border = palette.line;

    colors.red = palette.error_text();
    colors.red_light = palette.danger;
    colors.green = palette.success_text();
    colors.green_light = palette.success;
    colors.blue = palette.accent_text();
    colors.blue_light = palette.primary_hover;
    colors.yellow = palette.warning_text();
    colors.yellow_light = palette.warning;
}

fn sync_component_theme(mode: ThemeMode, window: Option<&mut Window>, cx: &mut App) {
    let comp_mode = match mode {
        ThemeMode::Dark => ComponentThemeMode::Dark,
        ThemeMode::Light => ComponentThemeMode::Light,
    };
    ComponentTheme::change(comp_mode, window, cx);
    let palette = KunTheme::for_mode(mode);
    ComponentTheme::update(cx, |theme| apply_component_palette(theme, &palette));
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
                &self.active_connection_ids(cx),
                &self
                    .terminal_workspace
                    .read(cx)
                    .ssh_profiles(crate::terminal_view::TerminalSessionStatus::Connecting, cx),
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
                    window,
                    cx,
                    move |tab, window, cx| {
                        if let Some(app) = app_for_tab.upgrade() {
                            app.update(cx, |this, cx| {
                                this.settings_tab = tab;
                                if tab == SettingsTab::Terminal {
                                    this.load_terminal_fonts(window, cx);
                                }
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
                    .child(self.render_sidebar(&theme, window, cx))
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
                                el.child(self.render_console_footer(&theme, window, cx))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn component_palette_syncs_semantic_and_surface_tokens_across_themes() {
        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            let palette = KunTheme::for_mode(mode);
            let mut theme = ComponentTheme::default();
            apply_component_palette(&mut theme, &palette);
            let colors = &theme.colors;
            assert_eq!(colors.info, palette.accent_text());
            assert_eq!(colors.success, palette.success_text());
            assert_eq!(colors.warning, palette.warning_text());
            assert_eq!(colors.danger, palette.error_text());
            assert_eq!(colors.link, palette.accent_text());
            assert_eq!(colors.list_highlight_foreground, palette.accent_text());
            assert_eq!(colors.progress_bar, palette.primary);
            assert_eq!(colors.slider_bar, palette.primary);
            assert_eq!(colors.popover, palette.surface);
            assert_eq!(colors.border, palette.line);
        }
    }
}
