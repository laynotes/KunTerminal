mod about_modal;
mod actions;
pub(crate) use actions::AskWithSelection;
pub(crate) mod ai_settings;
pub(crate) mod connections;
pub(crate) mod diagnostics;
pub(crate) mod guide;
pub(crate) mod ide;
pub(crate) mod mcp;
mod menu_bar;
pub(crate) mod preferences;
mod quick_open;
pub(crate) mod sftp;
pub(crate) mod shortcuts;
pub(crate) mod updates;

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui_kit::assets::IconName;
use gpui_kit::base::motion;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::{
    ActiveTheme, Icon, Selectable, Sizable, Theme as ComponentTheme,
    ThemeMode as ComponentThemeMode, WindowExt,
};
use gpui_kit::{
    AnyElement, App, Context, Entity, FocusHandle, SharedString, Window, WindowControlArea, div,
    prelude::*, px,
};
use kun_core::{ConfigLoadResult, ConfigStore, SessionBackend};

use self::connections::{ConnectedProfiles, ConnectionUi};
use self::menu_bar::AppMenuBar as TitleMenuBar;
use self::preferences::PreferenceInputs;
use self::sftp::SftpUi;
use crate::i18n::{Message, tr};
use crate::persistence::{AutoApplyAliases, DesktopRuntime, SavedBounds, SavedWindow};
use crate::terminal_workspace::TerminalWorkspace;
use crate::terminal_workspace::ai::PanelEvent;
use crate::theme::{AppearanceMode, KunTheme, ThemeChoice, ThemeMode, ThemeSkin};
use crate::views::connections::{render_connection_modal, render_connections_view};
use crate::views::controls::{icon_button, micro_button, toolbar_icon};
use crate::views::ide::render_ide_view;
use crate::views::settings::{SettingsTab, render_settings_view};
use crate::views::sftp::{
    render_file_operation, render_sftp_view, render_shortcut_editor, render_transfer_conflict,
};

pub(crate) const SIDEBAR_WIDTH: f32 = 56.0;

pub(crate) fn refresh_connected_profiles(cx: &mut App) {
    if cx.has_global::<ConnectedProfiles>() {
        ConnectedProfiles::refresh(cx);
    }
}

struct Appearance {
    choice: ThemeChoice,
    system_mode: ThemeMode,
    animate: bool,
    saved: ThemeChoice,
    revision: u64,
    pending: Option<gpui_kit::Task<()>>,
}

impl gpui_kit::Global for Appearance {}

impl Appearance {
    fn resolved_mode(&self) -> ThemeMode {
        match self.choice.appearance {
            AppearanceMode::Light => ThemeMode::Light,
            AppearanceMode::Dark => ThemeMode::Dark,
            AppearanceMode::System => self.system_mode,
        }
    }

    fn active_skin(&self) -> ThemeSkin {
        self.choice.active_skin(self.resolved_mode())
    }

    fn apply_motion(enabled: bool, cx: &mut App) {
        use gpui_kit::base::{ReduceMotionPreference, set_reduce_motion_preference};
        let preference = if enabled {
            ReduceMotionPreference::System
        } else {
            ReduceMotionPreference::Reduce
        };
        set_reduce_motion_preference(preference, cx);
    }

    fn init(
        choice: ThemeChoice,
        window_appearance: gpui_kit::WindowAppearance,
        animate: bool,
        cx: &mut App,
    ) -> (ThemeChoice, ThemeSkin) {
        if let Some(appearance) = cx.try_global::<Self>() {
            return (appearance.choice, appearance.active_skin());
        }
        Self::apply_motion(animate, cx);
        let system_mode = AppearanceMode::System.resolve(window_appearance);
        cx.set_global(Self {
            choice,
            system_mode,
            animate,
            saved: choice,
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
        let active_skin = choice.resolve(window_appearance);
        (choice, active_skin)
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
    theme_choice: ThemeChoice,
    active_skin: ThemeSkin,
    config_store: ConfigStore,
    config_info: ConfigLoadResult,
    preferences: PreferenceInputs,
    ai_settings: ai_settings::AiSettingsUi,
    pub(crate) connection_ui: ConnectionUi,
    quick_open: quick_open::QuickOpen,
    pub(crate) sftp: SftpUi,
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
    menu_bar: Option<Entity<TitleMenuBar>>,
    menu_state: Option<actions::MenuState>,
    /// Focus target on the app root so menu actions always have a dispatch path,
    /// even on pages that do not focus an input of their own.
    root_focus: FocusHandle,
    about_modal_open: bool,
    about_focus: FocusHandle,
    about_return_focus: Option<FocusHandle>,
    font_hud: Option<crate::feedback::Timed<String>>,
    /// Update notification manually opened from Help / About without leaving
    /// the current page.
    update_popup_open: bool,
    /// Version whose bottom-right update notification was dismissed in this
    /// window; auto checks stay quiet for it until a newer release appears.
    update_popup_dismissed: Option<String>,
}

impl KunTerminalApp {
    pub fn new(
        initial_connection: Option<String>,
        saved: Option<SavedWindow>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::init(initial_connection, saved, None, window, cx)
    }

    pub(crate) fn new_detached(
        detached: crate::terminal_workspace::DetachedPane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::init(None, None, Some(detached), window, cx)
    }

    fn init(
        initial_connection: Option<String>,
        saved: Option<SavedWindow>,
        detached: Option<crate::terminal_workspace::DetachedPane>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let config_store = cx.global::<DesktopRuntime>().config.clone();
        let mut config_info = config_store.load_readonly();
        mcp::register_window(&mut config_info.state.settings, cx);
        if let Some(setting) = cx.try_global::<AutoApplyAliases>() {
            config_info.state.settings.auto_apply_aliases = setting.0;
        } else {
            cx.set_global(AutoApplyAliases(
                config_info.state.settings.auto_apply_aliases,
            ));
        }
        cx.observe_global::<AutoApplyAliases>(|app, cx| {
            app.config_info.state.settings.auto_apply_aliases = cx.global::<AutoApplyAliases>().0;
            cx.notify();
        })
        .detach();
        cx.observe_global::<crate::terminal_view::history::History>(|app, cx| {
            if app.current_tab == MainTab::Settings && app.settings_tab == SettingsTab::QuickActions
            {
                cx.notify();
            }
        })
        .detach();
        updates::register_window(window, cx);
        if let Some(language) = cx.try_global::<crate::i18n::Language>() {
            config_info.state.settings.language = language.0.into();
        } else {
            crate::i18n::set_language(&config_info.state.settings.language, cx);
        }
        cx.observe_global::<crate::i18n::Language>(|app, cx| {
            app.config_info.state.settings.language = cx.global::<crate::i18n::Language>().0.into();
            app.sync_menus_forced(cx);
            cx.notify();
        })
        .detach();
        actions::bind_keys(cx, &config_info.state.settings.keybindings);
        menu_bar::init(cx);
        let root_focus = cx.focus_handle();
        let menu_bar =
            if cfg!(target_os = "macos") || !cx.has_global::<gpui_kit::base::GlobalState>() {
                None
            } else {
                Some(TitleMenuBar::new(cx))
            };
        let (initial_choice, initial_skin) = Appearance::init(
            ThemeChoice::from_settings(&config_info.state.settings),
            window.appearance(),
            config_info.state.settings.enable_animate,
            cx,
        );
        let initial_font_size = config_info.state.settings.terminal_font_size as f32;
        let commands_state = config_info.state.commands.clone();
        let port_forwards_state = config_info.state.port_forwards.clone();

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
        cx.observe_window_appearance(window, |app, window, cx| {
            app.handle_window_appearance_change(window, cx);
        })
        .detach();
        cx.observe_global::<Appearance>(|app, cx| {
            let (choice, skin, animate) = {
                let state = cx.global::<Appearance>();
                (state.choice, state.active_skin(), state.animate)
            };
            let mut changed = false;
            if app.config_info.state.settings.enable_animate != animate {
                app.config_info.state.settings.enable_animate = animate;
                changed = true;
            }
            if app.theme_choice != choice {
                app.theme_choice = choice;
                app.config_info.state.settings.theme = choice.appearance.as_str().into();
                app.config_info.state.settings.light_skin = choice.light_skin.id().into();
                app.config_info.state.settings.dark_skin = choice.dark_skin.id().into();
                changed = true;
            }
            if app.active_skin != skin {
                app.active_skin = skin;
                app.terminal_workspace
                    .update(cx, |ws, cx| ws.set_theme_skin(skin, cx));
                if let Some(terminal) = &app.ide.terminal {
                    terminal.update(cx, |view, cx| view.set_theme_skin(skin, cx));
                }
                changed = true;
            }
            if changed {
                cx.notify();
            }
        })
        .detach();
        sync_component_theme(initial_skin, Some(window), cx);

        let backend = cx.global::<DesktopRuntime>().backend.clone();
        let startup_error = cx.global::<DesktopRuntime>().startup_error.clone();
        let layout_id = saved
            .as_ref()
            .map(|layout| layout.id.clone())
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let layout_bounds = saved_bounds(window);
        let window_id = window.window_handle().window_id();
        let app_weak = cx.entity().downgrade();
        let init_app = app_weak.clone();

        let terminal_workspace = cx.new(|cx| {
            let mut ws = TerminalWorkspace::new(
                Arc::clone(&backend),
                initial_skin,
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
            ws.set_port_forwards(port_forwards_state);
            ws
        });
        cx.global_mut::<DesktopRuntime>()
            .register_workspace(window.window_handle(), terminal_workspace.downgrade());
        let ai_panel = terminal_workspace.read(cx).ai_panel.clone();
        cx.subscribe_in(
            &ai_panel,
            window,
            |app, _, event: &PanelEvent, window, cx| {
                // A background write can finish while another page is visible.
                if let PanelEvent::FileWritten {
                    connection_id,
                    switch_action_id,
                    path,
                } = event
                {
                    app.ide_ai_file_written(
                        connection_id,
                        switch_action_id.as_deref(),
                        path,
                        window,
                        cx,
                    );
                    return;
                }
                if app.current_tab != MainTab::Ide {
                    return;
                }
                match event {
                    PanelEvent::CloseIde if !app.ide.layout.ai_collapsed => {
                        app.handle_ide_action(ide::IdeAction::ToggleAi, window, cx);
                    }
                    PanelEvent::OpenIdeTerminal(id)
                        if app
                            .ide
                            .profile
                            .as_ref()
                            .is_some_and(|profile| &profile.id == id)
                            && app.ide.terminal.as_ref().is_none_or(|terminal| {
                                terminal.read(cx).status
                                    == crate::terminal_view::TerminalSessionStatus::Closed
                            }) =>
                    {
                        app.handle_ide_action(ide::IdeAction::Terminal, window, cx);
                    }
                    PanelEvent::RevealIdeTerminal(session) => {
                        if let Some(terminal) = &app.ide.terminal
                            && terminal.read(cx).session_id == *session
                        {
                            app.ide.layout.terminal_collapsed = false;
                            window.focus(&terminal.read(cx).focus_handle.clone(), cx);
                            cx.notify();
                        }
                    }
                    _ => {}
                }
            },
        )
        .detach();
        cx.observe_in(&terminal_workspace, window, |app, _, window, cx| {
            app.record_layout(cx);
            app.present_ssh_confirmation(window, cx);
            app.sync_menus(cx);
            cx.notify();
        })
        .detach();
        // When the focused element unmounts (switching to a page without its
        // own input, closing a dialog, ...), fall back to the app root so
        // title-bar menu actions still have a dispatch path.
        cx.on_focus_lost(window, |app, window, cx| {
            window.focus(&app.root_focus, cx);
        })
        .detach();
        cx.subscribe_in(
            &terminal_workspace,
            window,
            |app, ws, due: &crate::terminal_workspace::RetryDue, window, cx| {
                if let Some(conn) = ws.update(cx, |ws, cx| ws.begin_retry(due, cx)) {
                    app.connect_ssh_pane(due.pane.clone(), conn, window, cx);
                }
            },
        )
        .detach();
        cx.observe_window_bounds(window, |app, window, cx| {
            app.layout_bounds = saved_bounds(window);
            app.record_layout(cx);
        })
        .detach();

        let mut logs = vec![ConsoleLog {
            time: formatted_hms(),
            level: "info".to_string(),
            message: if backend.is_daemon() {
                "KunTerminal 会话服务已连接"
            } else {
                "KunTerminal 核心已启动（同进程模式）"
            }
            .into(),
        }];
        if let Some(error) = startup_error {
            crate::diagnostics::record(crate::diagnostics::Kind::ServiceError);
            logs.push(ConsoleLog {
                time: formatted_hms(),
                level: "warning".into(),
                message: error.into(),
            });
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
            crate::diagnostics::record(crate::diagnostics::Kind::ConfigError);
            logs.push(ConsoleLog {
                time: formatted_hms(),
                level: "warning".to_string(),
                message: warn.clone().into(),
            });
        }

        let panels = saved
            .as_ref()
            .map(|layout| layout.panels)
            .unwrap_or_default();
        let ws_init = terminal_workspace.clone();
        window.defer(cx, move |window, cx| {
            if let Some(detached) = detached {
                ws_init.update(cx, |ws, cx| ws.adopt_detached_pane(detached, window, cx));
            } else if let Some(layout) = saved {
                ws_init.update(cx, |ws, cx| ws.restore(layout, window, cx));
            } else if let Some(id) = initial_connection {
                let _ = init_app.update(cx, |app, cx| app.duplicate_terminal(&id, window, cx));
            }
            ws_init.update(cx, |ws, cx| {
                if ws.tab_count() == 0 {
                    ws.open_new_local_tab(window, cx);
                }
            });
            let _ = init_app.update(cx, |app, cx| {
                app.layout_ready = true;
                app.record_layout(cx);
            });
        });

        let mut app = Self {
            current_tab: MainTab::Terminal,
            settings_tab: SettingsTab::Basic,
            theme_choice: initial_choice,
            active_skin: initial_skin,
            config_store,
            ai_settings: ai_settings::AiSettingsUi::new(&config_info.state.settings.ai, window, cx),
            preferences: PreferenceInputs::new(&config_info.state.settings, window, cx),
            config_info,
            connection_ui: ConnectionUi::new(window, cx),
            quick_open: quick_open::QuickOpen::new(window, cx),
            sftp: SftpUi::new(window, cx),
            ide: ide::IdeState::new(panels, window, cx),
            backend,
            terminal_workspace,
            console_expanded: false,
            logs,
            layout_id,
            window_id,
            layout_bounds,
            layout_ready: false,
            pending_layout_save: None,
            menu_bar,
            menu_state: None,
            root_focus,
            about_modal_open: false,
            about_focus: cx.focus_handle(),
            about_return_focus: None,
            font_hud: None,
            update_popup_open: false,
            update_popup_dismissed: None,
        };
        app.sync_menus(cx);
        app
    }

    /// Whether terminal font-size commands apply to what is currently visible.
    pub(crate) fn terminal_font_visible(&self) -> bool {
        matches!(self.current_tab, MainTab::Terminal | MainTab::Ide)
    }

    pub(super) fn show_font_hud(&mut self, message: String, cx: &mut Context<Self>) {
        self.font_hud = Some(crate::feedback::Timed::with_duration(
            message,
            Duration::from_millis(1400),
            cx,
            |app| app.font_hud = None,
        ));
        cx.notify();
    }

    fn render_font_hud(&self, theme: &KunTheme) -> Option<AnyElement> {
        use gpui_kit::base::TestSupportExt;
        let hud = self.font_hud.as_ref()?;
        Some(
            div()
                .id("font-size-hud")
                .test_support()
                .absolute()
                .top(px(12.0))
                .right(px(16.0))
                .px(px(12.0))
                .py(px(6.0))
                .rounded(px(8.0))
                .bg(theme.surface)
                .border_1()
                .border_color(theme.line)
                .shadow_md()
                .flex()
                .items_center()
                .gap(px(6.0))
                .text_xs()
                .font_weight(gpui_kit::FontWeight::MEDIUM)
                .text_color(theme.text)
                .child(
                    Icon::new(IconName::ALargeSmall)
                        .size(px(13.0))
                        .text_color(theme.accent_text()),
                )
                .child(hud.to_string())
                .into_any_element(),
        )
    }

    fn menu_state(&self, cx: &App) -> actions::MenuState {
        let ws = self.terminal_workspace.read(cx);
        let terminal_page = self.current_tab == MainTab::Terminal;
        actions::MenuState {
            terminal_page,
            has_terminal_tab: ws.tab_count() > 0,
            has_split_panes: ws.has_split_panes(),
            pane_zoomed: ws.is_active_pane_zoomed(),
            last_closed_tab: ws.last_closed_tab_title(),
            terminal_font: self.terminal_font_visible(),
            font_size: ws.font_size().round() as i32,
            drawer: if terminal_page {
                ws.active_drawer()
            } else {
                None
            },
            quick_open_blocked: !self.quick_open.visible() && self.quick_open_blocked(cx),
            provider_editor_open: self.ai_settings.provider_editor_open(),
        }
    }

    pub(crate) fn sync_menus(&mut self, cx: &mut Context<Self>) {
        self.install_menus(false, cx);
    }

    fn sync_menus_forced(&mut self, cx: &mut Context<Self>) {
        self.install_menus(true, cx);
    }

    fn install_menus(&mut self, force: bool, cx: &mut Context<Self>) {
        let state = self.menu_state(cx);
        if !force && self.menu_state.as_ref() == Some(&state) {
            return;
        }
        self.menu_state = Some(state.clone());
        let specs = actions::install_menus(cx, state);
        if let Some(bar) = &self.menu_bar {
            bar.update(cx, |bar, cx| bar.set_menus(specs, cx));
        }
    }

    pub(crate) fn update_port_forwards_cache(&mut self, rules: Vec<kun_proto::PortForwardRule>) {
        self.config_info.state.port_forwards = rules;
        self.config_info.loaded_from_disk = true;
    }

    fn record_layout(&mut self, cx: &mut Context<Self>) {
        if !self.layout_ready {
            return;
        }
        let mut state = self
            .terminal_workspace
            .read(cx)
            .layout(self.layout_id.clone(), self.layout_bounds);
        state.panels.ide_ai_collapsed = self.ide.layout.ai_collapsed;
        state.panels.ide_ai_width = self.ide.layout.ai_width;
        if !self.backend.is_daemon() {
            state.tabs.clear();
            state.active = None;
        }
        if cx
            .global_mut::<DesktopRuntime>()
            .record(self.window_id, state)
        {
            self.pending_layout_save = Some(cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(500))
                    .await;
                let _ = this.update(cx, |app, cx| {
                    if let Err(err) = cx.global_mut::<DesktopRuntime>().flush() {
                        app.push_log(
                            "warning",
                            Message::Failure("保存窗口布局失败。", err.to_string()),
                            cx,
                        );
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

    fn handle_window_appearance_change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let system_mode = AppearanceMode::System.resolve(window.appearance());
        let changed_skin = {
            let state = cx.global_mut::<Appearance>();
            if state.system_mode == system_mode {
                None
            } else {
                let prev_skin = state.active_skin();
                state.system_mode = system_mode;
                let next_skin = state.active_skin();
                (next_skin != prev_skin).then_some(next_skin)
            }
        };
        if let Some(skin) = changed_skin {
            sync_component_theme(skin, Some(window), cx);
        }
    }

    fn set_appearance_mode(
        &mut self,
        mode: AppearanceMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = cx.global::<Appearance>().choice;
        if current.appearance == mode {
            return;
        }
        let log_message = match mode {
            AppearanceMode::Dark => "已切换为深色主题",
            AppearanceMode::Light => "已切换为浅色主题",
            AppearanceMode::System => "已切换为跟随系统主题",
        };
        self.apply_theme_choice(current.with_appearance(mode), Some(log_message), window, cx);
    }

    fn set_theme_skin(&mut self, skin: ThemeSkin, window: &mut Window, cx: &mut Context<Self>) {
        let current = cx.global::<Appearance>().choice;
        let next = current.with_skin(skin);
        if next == current {
            return;
        }
        self.apply_theme_choice(next, None, window, cx);
    }

    fn apply_theme_choice(
        &mut self,
        next: ThemeChoice,
        log_message: Option<&'static str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let system_mode = AppearanceMode::System.resolve(window.appearance());
        let (prev_skin, next_skin, revision, previous) = {
            let appearance = cx.global_mut::<Appearance>();
            let prev_skin = appearance.active_skin();
            appearance.choice = next;
            appearance.system_mode = system_mode;
            appearance.revision += 1;
            (
                prev_skin,
                appearance.active_skin(),
                appearance.revision,
                appearance.pending.take(),
            )
        };
        let store = self.config_store.clone();
        if next_skin != prev_skin {
            sync_component_theme(next_skin, Some(window), cx);
        }
        // Serialize writes across windows. Only the latest choice may roll back the UI.
        let save = cx.spawn_in(window, async move |this, cx| {
            if let Some(previous) = previous {
                previous.await;
            }
            let result = cx
                .background_executor()
                .spawn(async move {
                    store.save_appearance(
                        next.appearance.as_str(),
                        next.light_skin.id(),
                        next.dark_skin.id(),
                    )
                })
                .await;
            let rollback = gpui_kit::AsyncApp::update_global::<Appearance, _>(cx, |state, _| {
                if result.is_ok() {
                    state.saved = next;
                    None
                } else if state.revision == revision {
                    state.choice = state.saved;
                    Some(state.active_skin())
                } else {
                    None
                }
            });
            if let Some(skin) = rollback {
                gpui_kit::AsyncApp::update(cx, |cx| sync_component_theme(skin, None, cx));
            }
            let _ = this.update_in(cx, |app, window, cx| {
                match result {
                    Ok(()) => {
                        app.config_info.loaded_from_disk = true;
                        app.config_info.warning = None;
                    }
                    Err(err) if rollback.is_some() => {
                        let message = Message::Failure("保存主题失败。", err.to_string());
                        window.push_notification(
                            crate::views::controls::error_notification(message.text(), cx),
                            cx,
                        );
                        app.push_log("warning", message, cx);
                    }
                    Err(_) => {}
                }
                cx.notify();
            });
        });
        cx.global_mut::<Appearance>().pending = Some(save);
        if let Some(log_message) = log_message {
            self.push_log("info", log_message, cx);
        }
        cx.notify();
    }

    fn switch_tab(&mut self, tab: MainTab, window: &mut Window, cx: &mut Context<Self>) {
        if tab != MainTab::Settings {
            self.preferences.shortcuts.cancel();
        }
        self.current_tab = tab;
        if tab == MainTab::Connections {
            window.focus(&self.connection_ui.table_focus, cx);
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
        if tab == MainTab::Settings {
            self.refresh_daemon_status(cx);
            if self.settings_tab == SettingsTab::Diagnostics {
                self.refresh_diagnostics(cx);
            } else if self.settings_tab == SettingsTab::Ai {
                self.refresh_ai_channel();
            }
        }
        self.sync_menus(cx);
        cx.notify();
    }

    pub(crate) fn open_ai_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings_tab = SettingsTab::Ai;
        self.ai_settings.show_provider = true;
        self.reload_ai_provider_form(cx);
        self.switch_tab(MainTab::Settings, window, cx);
    }

    pub(crate) fn ide_file_state(&self) -> &ide::IdeState {
        &self.ide
    }

    pub(crate) fn open_ai_memory_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings_tab = SettingsTab::Ai;
        self.ai_settings.select_memory_tab();
        self.switch_tab(MainTab::Settings, window, cx);
    }

    #[cfg(test)]
    pub(crate) fn terminal_workspace_entity(&self) -> Entity<TerminalWorkspace> {
        self.terminal_workspace.clone()
    }

    #[cfg(test)]
    pub(crate) fn current_tabs(&self) -> (MainTab, SettingsTab) {
        (self.current_tab, self.settings_tab)
    }

    fn render_titlebar(&self, window: &Window, theme: &KunTheme) -> Option<AnyElement> {
        if window.is_fullscreen() {
            return None;
        }
        if cfg!(target_os = "macos") {
            return Some(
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
            );
        }
        let menu_bar = self.menu_bar.clone()?;
        Some(
            gpui_kit::component::TitleBar::new()
                .child(
                    div()
                        .h_full()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(theme.secondary_text())
                                .child("KunTerminal"),
                        )
                        .child(div().h_full().flex_1().min_w_0().child(menu_bar)),
                )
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
            (
                MainTab::Connections,
                IconName::Server,
                crate::i18n::tr("连接管理"),
                false,
            ),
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
            (
                MainTab::Settings,
                IconName::Settings,
                crate::i18n::tr("系统设置"),
                updates::has_badge(cx),
            ),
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
                                            if tab == MainTab::Settings && show_badge {
                                                this.settings_tab = SettingsTab::About;
                                            }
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
                                            .bg(theme.accent_text()),
                                    )
                                })
                        },
                    )),
            )
            .child(div().flex_1())
            .when_some(
                mcp::render_sidebar_entry(theme, cx.weak_entity(), cx),
                |el, entry| el.child(entry).child(div().h(px(4.0))),
            )
            .child(self.quick_open_button(theme, window, cx))
            .child(div().h(px(4.0)))
            .child(
                toolbar_icon(
                    icon_button(
                        "sidebar-theme-toggle-btn",
                        match self.active_skin.mode() {
                            ThemeMode::Dark => IconName::Sun,
                            ThemeMode::Light => IconName::Moon,
                        },
                        crate::i18n::tr(match self.active_skin.mode() {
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
                    let next = match this.active_skin.mode() {
                        ThemeMode::Dark => AppearanceMode::Light,
                        ThemeMode::Light => AppearanceMode::Dark,
                    };
                    this.set_appearance_mode(next, window, cx);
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
            if self.console_expanded {
                0.5_f32
            } else {
                0.0_f32
            },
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
                            .child(div().size(px(7.0)).rounded_full().bg(theme.accent_text()))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui_kit::FontWeight::BOLD)
                                    .text_color(theme.muted)
                                    .child(format!(
                                        "{} ({})",
                                        tr("通信监视控制台"),
                                        self.logs.len()
                                    )),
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

    theme.notification.placement = gpui_kit::Anchor::BottomCenter;
    // Each toast sizes to its content within this centered stack.
    theme.notification.width = px(280.0);
    theme.notification.margins = gpui_kit::component::Edges {
        top: px(52.0),
        right: px(16.0),
        bottom: px(28.0),
        left: px(16.0),
    };
    theme.notification.max_items = 3;

    let mut highlight = (*theme.highlight_theme).clone();
    highlight.appearance = match palette.mode {
        ThemeMode::Dark => ComponentThemeMode::Dark,
        ThemeMode::Light => ComponentThemeMode::Light,
    };
    highlight.style.editor_background = Some(palette.surface);
    highlight.style.editor_foreground = Some(palette.text);
    highlight.style.editor_active_line = Some(palette.surface_hover);
    highlight.style.editor_line_number = Some(palette.muted);
    highlight.style.editor_active_line_number = Some(palette.text);
    highlight.style.editor_gutter_background = Some(palette.surface);
    theme.highlight_theme = Arc::new(highlight);
}

fn sync_component_theme(skin: ThemeSkin, window: Option<&mut Window>, cx: &mut App) {
    let comp_mode = match skin.mode() {
        ThemeMode::Dark => ComponentThemeMode::Dark,
        ThemeMode::Light => ComponentThemeMode::Light,
    };
    ComponentTheme::change(comp_mode, window, cx);
    let palette = KunTheme::for_skin(skin);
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
        let theme = KunTheme::for_skin(self.active_skin);
        let show_console =
            self.current_tab != MainTab::Terminal && self.current_tab != MainTab::Ide;

        let main_content: AnyElement = match self.current_tab {
            MainTab::Terminal => self.terminal_workspace.clone().into_any_element(),
            MainTab::Connections => render_connections_view(
                &self.config_info.state.settings,
                &self.config_info.state.connections,
                &self.config_info.state.connection_groups,
                &self.config_info.state.group_jump_hosts,
                &self.config_info.state.port_forwards,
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
            MainTab::Ide => render_ide_view(
                &self.ide,
                &self.config_info.state.connections,
                self.terminal_workspace.read(cx).ai_panel.clone(),
                &theme,
                window,
                cx,
            ),
            MainTab::Settings => {
                let font_size = self.terminal_workspace.read(cx).font_size();
                let app_for_tab = cx.entity().downgrade();
                let app_for_appearance = cx.entity().downgrade();
                let app_for_skin = cx.entity().downgrade();
                let app_for_font = cx.entity().downgrade();
                render_settings_view(
                    self.settings_tab,
                    &theme,
                    self.theme_choice,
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
                                if tab != SettingsTab::QuickActions {
                                    this.preferences.shortcuts.cancel();
                                }
                                if tab == SettingsTab::Terminal {
                                    this.load_terminal_fonts(window, cx);
                                } else if tab == SettingsTab::Ai {
                                    this.refresh_ai_channel();
                                    ai_settings::AiProviders::ensure_local_models(cx);
                                } else if tab == SettingsTab::Diagnostics {
                                    this.refresh_diagnostics(cx);
                                } else if matches!(tab, SettingsTab::Basic | SettingsTab::About) {
                                    this.refresh_daemon_status(cx);
                                }
                                cx.notify();
                            });
                        }
                    },
                    move |mode, window, cx| {
                        if let Some(app) = app_for_appearance.upgrade() {
                            app.update(cx, |this, cx| {
                                this.set_appearance_mode(mode, window, cx);
                            });
                        }
                    },
                    move |skin, window, cx| {
                        if let Some(app) = app_for_skin.upgrade() {
                            app.update(cx, |this, cx| {
                                this.set_theme_skin(skin, window, cx);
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

        let menu_state = self.menu_state(cx);
        let terminal_ready = menu_state.terminal_page && menu_state.has_terminal_tab;
        let can_reopen = menu_state.terminal_page && menu_state.last_closed_tab.is_some();
        let root = div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.canvas)
            .text_color(theme.text)
            .overflow_hidden()
            .track_focus(&self.root_focus)
            .on_action(cx.listener(Self::on_quit_request))
            .on_action(cx.listener(Self::on_new_window))
            .on_action(cx.listener(Self::on_check_updates))
            .when(cfg!(target_os = "macos"), |el| {
                el.on_action(cx.listener(Self::on_minimize_window))
                    .on_action(cx.listener(Self::on_zoom_window))
                    .on_action(cx.listener(Self::on_toggle_fullscreen))
            })
            .when(!menu_state.provider_editor_open, |el| {
                el.on_action(cx.listener(Self::on_new_local_tab))
                    .on_action(cx.listener(Self::on_open_settings))
                    .on_action(cx.listener(Self::on_open_diagnostics))
                    .on_action(cx.listener(Self::on_open_interactive_guide))
                    .on_action(cx.listener(Self::on_open_website))
                    .on_action(cx.listener(Self::on_open_about))
                    .on_action(cx.listener(Self::on_toggle_forwards))
                    .on_action(cx.listener(Self::on_toggle_history))
                    .on_action(cx.listener(Self::on_toggle_commands))
                    .on_action(cx.listener(Self::on_toggle_ai))
            })
            .when(!menu_state.quick_open_blocked, |el| {
                el.on_action(cx.listener(Self::on_quick_open))
            })
            // Native macOS menus validate items through action availability,
            // so listeners for disabled commands must not be registered.
            .when(terminal_ready, |el| {
                el.on_action(cx.listener(Self::on_close_tab_or_pane))
                    .on_action(cx.listener(Self::on_split_horizontal))
                    .on_action(cx.listener(Self::on_split_vertical))
                    .on_action(cx.listener(Self::on_find_in_terminal))
                    .on_action(cx.listener(Self::on_clear_terminal))
            })
            .when(terminal_ready && menu_state.has_split_panes, |el| {
                el.on_action(cx.listener(Self::on_focus_prev_pane))
                    .on_action(cx.listener(Self::on_focus_next_pane))
                    .on_action(cx.listener(Self::on_toggle_zoom_pane))
                    .on_action(cx.listener(Self::on_equalize_splits))
            })
            .when(can_reopen, |el| {
                el.on_action(cx.listener(Self::on_reopen_closed_tab))
            })
            .when(
                menu_state.terminal_font && menu_state.font_size < actions::MAX_FONT_SIZE,
                |el| el.on_action(cx.listener(Self::on_increase_font_size)),
            )
            .when(
                menu_state.terminal_font && menu_state.font_size > actions::MIN_FONT_SIZE,
                |el| el.on_action(cx.listener(Self::on_decrease_font_size)),
            )
            .when(
                menu_state.terminal_font && menu_state.font_size != actions::DEFAULT_FONT_SIZE,
                |el| el.on_action(cx.listener(Self::on_reset_font_size)),
            );
        root.children(self.render_titlebar(window, &theme))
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
                                    .relative()
                                    .flex_1()
                                    .min_h_0()
                                    .overflow_hidden()
                                    .child(main_content)
                                    .children(self.render_font_hud(&theme)),
                            )
                            .when(show_console, |el| {
                                el.child(self.render_console_footer(&theme, window, cx))
                            }),
                    ),
            )
            .when(
                self.current_tab == MainTab::Sftp
                    && self.connection_ui.editor.is_none()
                    && self.connection_ui.group_editor.is_none()
                    && self.connection_ui.confirmation.is_none(),
                |el| el.children(render_transfer_conflict(&self.sftp, &theme, cx)),
            )
            .children(render_connection_modal(
                &self.connection_ui,
                &self.all_connection_group_names(),
                &self.config_info.state.connections,
                &self.config_info.state.group_jump_hosts,
                &theme,
                cx,
            ))
            .children(self.terminal_workspace.read(cx).render_port_forward_modal(
                self.terminal_workspace.downgrade(),
                &self.config_info.state.connections,
                &self.config_info.state.connection_groups,
                &theme,
                cx,
            ))
            .when(self.current_tab == MainTab::Sftp, |el| {
                el.children(render_file_operation(&self.sftp, &theme, cx))
                    .children(render_shortcut_editor(&self.sftp, &theme, cx))
            })
            .children(self.render_provider_dialog(&theme, window, cx))
            .children(self.render_about_modal(&theme, window, cx))
            .children(self.render_quick_open(&theme, window, cx))
            .children(updates::render_popup(self, &theme, window, cx))
    }
}

fn saved_bounds(window: &Window) -> SavedBounds {
    let bounds = window.bounds();
    SavedBounds {
        x: bounds.origin.x.into(),
        y: bounds.origin.y.into(),
        width: bounds.size.width.into(),
        height: bounds.size.height.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal_view::TerminalSessionStatus;
    use gpui_kit::{TestAppContext, base::Root, test::TestWindowExt};

    #[gpui_kit::test]
    fn notifications_fit_each_message_and_wrap_at_the_stack_width(cx: &mut TestAppContext) {
        use crate::views::controls::{
            error_notification, notice_notification, warning_notification,
        };

        cx.update(|cx| {
            gpui_kit::init(cx);
            ComponentTheme::update(cx, |theme| {
                apply_component_palette(theme, &KunTheme::light())
            });
        });
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|_| gpui_kit::EmptyView);
            Root::new(view, window, cx)
        });
        cx.update(|window, cx| {
            window.push_notification(warning_notification("已断开", cx), cx);
            window.push_notification(notice_notification("已启动 dsc-数据库", cx), cx);
            window.push_notification(
                error_notification("Port forwarding failed. ".repeat(5), cx),
                cx,
            );
            window.render_frame(cx);
        });
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(600));
        cx.update(|window, cx| {
            window.render_frame(cx);
            let mut cards: Vec<_> = window
                .find_all("notification")
                .into_iter()
                .map(|card| card.bounds())
                .collect();
            cards.sort_by_key(|card| card.size.width);
            let [short, mixed, long] = cards[..] else {
                panic!("expected three notifications");
            };
            assert!(short.size.width < mixed.size.width);
            assert!(mixed.size.width < long.size.width);
            assert_eq!(long.size.width, cx.theme().notification.width);
            assert_eq!(short.size.height, mixed.size.height);
            assert!(long.size.height > mixed.size.height);
            let center = window.fully_visible_bounds().center().x;
            for card in cards {
                assert!((card.center().x - center).abs() <= px(1.));
            }
        });
    }

    #[gpui_kit::test]
    fn ssh_connect_button_and_reconnect_use_the_same_pane(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let config = ConfigStore::at(dir.path().join("config.json"));
        cx.update(|cx| {
            cx.set_global(DesktopRuntime::with_config(config));
            cx.set_global(ai_settings::AiProviders::default());
            gpui_kit::init(cx);
        });
        let mut app = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| {
                let mut view = KunTerminalApp::new(None, None, window, cx);
                view.current_tab = MainTab::Connections;
                // An empty username fails validation before any network I/O.
                view.config_info
                    .state
                    .connections
                    .push(kun_proto::Connection {
                        id: "direct".into(),
                        host: "127.0.0.1".into(),
                        protocol: "ssh".into(),
                        ..Default::default()
                    });
                view
            });
            app = Some(view.clone());
            Root::new(view, window, cx)
        });
        let app = app.unwrap();
        let pane = cx.update(|window, cx| {
            window.render_frame(cx);
            window.click("connect", cx);
            let app = app.read(cx);
            assert_eq!(app.current_tab, MainTab::Terminal);
            let ws = app.terminal_workspace.read(cx);
            let id = ws.active_pane_id().unwrap();
            assert!(ws.is_connecting(id, cx));
            id.to_owned()
        });
        cx.update(|window, cx| window.render_frame(cx));
        cx.run_until_parked();
        cx.update(|window, cx| {
            let ws = app.read(cx).terminal_workspace.read(cx);
            assert_eq!(
                ws.ssh_profiles(TerminalSessionStatus::Closed, cx),
                ["direct"]
            );
            window.press("enter", cx);
        });
        cx.update(|_, cx| {
            let ws = app.read(cx).terminal_workspace.read(cx);
            assert_eq!(ws.active_pane_id(), Some(pane.as_str()));
            assert!(ws.is_connecting(&pane, cx));
        });
    }

    #[test]
    fn component_palette_syncs_semantic_and_surface_tokens_across_themes() {
        for skin in ThemeSkin::ALL {
            let palette = KunTheme::for_skin(skin);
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
            assert_eq!(theme.notification.placement, gpui_kit::Anchor::BottomCenter);
            assert_eq!(theme.notification.width, px(280.0));
            assert_eq!(
                theme.highlight_theme.style.editor_background,
                Some(palette.surface)
            );
        }
    }
}
