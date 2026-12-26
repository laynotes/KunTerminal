mod fonts;

use gpui_kit::component::WindowExt;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{App, AppContext, Context, Entity, PathPromptOptions, Task, Window};
use kun_core::daemon::{DaemonBackend, DaemonStatus};
use kun_proto::{
    ReconnectSettings, Settings, TerminalBellMode, TerminalCursorStyle, TerminalRightClickAction,
};
use std::time::Duration;

use super::connections::ConnectedProfiles;
use super::{Appearance, KunTerminalApp};
use crate::feedback::{FormError, Timed};
use crate::terminal_view::TerminalPreferences;
use crate::terminal_view::history::History;

const AUTOSAVE_DELAY: Duration = Duration::from_millis(350);

fn delayed_save(
    window: &mut Window,
    cx: &mut Context<KunTerminalApp>,
    save: fn(&mut KunTerminalApp, &mut Window, &mut Context<KunTerminalApp>),
) -> Task<()> {
    let timer = cx.background_executor().timer(AUTOSAVE_DELAY);
    cx.spawn_in(window, async move |this, cx| {
        timer.await;
        let _ = this.update_in(cx, save);
    })
}

#[derive(Clone, Copy)]
struct ConnectionPreferences {
    keepalive: i32,
    transfers: i32,
    reconnect: ReconnectSettings,
}

impl gpui_kit::Global for ConnectionPreferences {}

impl From<&Settings> for ConnectionPreferences {
    fn from(value: &Settings) -> Self {
        Self {
            keepalive: value.keepalive,
            transfers: value.max_transfers,
            reconnect: value.ssh_reconnect,
        }
    }
}

pub(crate) struct PreferenceInputs {
    pub diagnostics: super::diagnostics::Center,
    pub shortcuts: super::shortcuts::ShortcutsUi,
    pub keepalive: Entity<InputState>,
    pub attempts: Entity<InputState>,
    pub initial_delay: Entity<InputState>,
    pub max_delay: Entity<InputState>,
    pub transfers: Entity<InputState>,
    pub frequency_min: Entity<InputState>,
    pub scrollback_lines: Entity<InputState>,
    pub terminal_shell: Entity<InputState>,
    pub local_home: Entity<InputState>,
    pub available_shells: Vec<String>,
    terminal_autosave: Option<Task<()>>,
    pub terminal_error: Option<&'static str>,
    pub mcp_http_port: Entity<InputState>,
    pub mcp_http_origin: Entity<InputState>,
    pub mcp_cfg_client_name: Entity<InputState>,
    frequency_autosave: Option<Task<()>>,
    connection_autosave: Option<Task<()>>,
    pub connection_error: Option<&'static str>,
    pub font: Option<fonts::FontPicker>,
    font_scan: Option<Task<()>>,
    font_autosave: Option<Task<()>>,
    pub daemon_status: DaemonStatus,
    pub daemon_stopping: bool,
    pub daemon_error: Option<Timed<String>>,
    daemon_probe: Option<Task<()>>,
    pub error: Option<FormError>,
    pub font_license: Option<usize>,
}

impl PreferenceInputs {
    pub(super) fn new(
        settings: &Settings,
        window: &mut Window,
        cx: &mut Context<KunTerminalApp>,
    ) -> Self {
        cx.observe_global_in::<ConnectionPreferences>(window, |app, window, cx| {
            let current = *cx.global::<ConnectionPreferences>();
            let settings = &mut app.config_info.state.settings;
            let previous = ConnectionPreferences::from(&*settings);
            settings.keepalive = current.keepalive;
            settings.max_transfers = current.transfers;
            settings.ssh_reconnect = current.reconnect;
            let fields = &app.preferences;
            // set_value does not emit Change. A pending edit in this window wins.
            for (input, old, new) in [
                (&fields.keepalive, previous.keepalive, current.keepalive),
                (&fields.transfers, previous.transfers, current.transfers),
                (
                    &fields.attempts,
                    previous.reconnect.attempts as i32,
                    current.reconnect.attempts as i32,
                ),
                (
                    &fields.initial_delay,
                    previous.reconnect.initial_seconds as i32,
                    current.reconnect.initial_seconds as i32,
                ),
                (
                    &fields.max_delay,
                    previous.reconnect.max_seconds as i32,
                    current.reconnect.max_seconds as i32,
                ),
            ] {
                if old != new && input.read(cx).value().trim().parse::<i32>() == Ok(old) {
                    input.update(cx, |field, cx| field.set_value(new.to_string(), window, cx));
                }
            }
            if previous.transfers != current.transfers {
                app.start_sftp_transfers(window, cx);
            }
            app.terminal_workspace
                .update(cx, |ws, cx| ws.recheck_retries(cx));
            cx.notify();
        })
        .detach();
        cx.observe_global_in::<TerminalPreferences>(window, |app, window, cx| {
            let current = cx.global::<TerminalPreferences>().clone();
            let previous = TerminalPreferences::from_settings(&app.config_info.state.settings);
            let settings = &mut app.config_info.state.settings;
            settings.terminal_font_size = current.font_size;
            settings.terminal_font_family = current.font_family.clone();
            settings.terminal_line_height_percent = current.line_height_percent;
            settings.terminal_cursor_style = current.cursor_style;
            settings.terminal_cursor_blink = current.cursor_blink;
            settings.terminal_copy_on_select = current.copy_on_select;
            settings.terminal_right_click_action = current.right_click_action;
            settings.terminal_scrollback_lines = current.scrollback_lines;
            settings.terminal_confirm_multiline_paste = current.confirm_multiline_paste;
            settings.terminal_selection_ask_ai = current.selection_ask_ai;
            settings.terminal_option_as_meta = current.option_as_meta;
            settings.terminal_shell = current.shell.clone();
            settings.local_home = current.local_home.clone();
            settings.terminal_theme = current.theme.clone();
            settings.terminal_bell = current.bell;
            let fields = &app.preferences;
            if previous.scrollback_lines != current.scrollback_lines
                && fields.scrollback_lines.read(cx).value().trim().parse::<u32>()
                    == Ok(previous.scrollback_lines)
            {
                fields.scrollback_lines.update(cx, |field, cx| {
                    field.set_value(current.scrollback_lines.to_string(), window, cx)
                });
            }
            if previous.shell != current.shell
                && fields.terminal_shell.read(cx).value().trim() == previous.shell
            {
                fields
                    .terminal_shell
                    .update(cx, |field, cx| field.set_value(current.shell, window, cx));
            }
            if previous.local_home != current.local_home
                && fields.local_home.read(cx).value().trim() == previous.local_home
            {
                fields
                    .local_home
                    .update(cx, |field, cx| field.set_value(current.local_home, window, cx));
            }
            cx.notify();
        })
        .detach();
        cx.on_release(|app, cx| app.flush_preference_edits(cx))
            .detach();
        cx.on_app_quit(|app, cx| {
            app.flush_preference_edits(cx);
            std::future::ready(())
        })
        .detach();
        let input = |value: String, window: &mut Window, cx: &mut Context<KunTerminalApp>| {
            cx.new(|cx| InputState::new(window, cx).default_value(value))
        };
        let numeric_input = |value: i32, min: f64, max: f64, step: f64, window: &mut Window, cx: &mut Context<KunTerminalApp>| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value(value.to_string())
                    .min(min)
                    .max(max)
                    .step(step)
                    .validate(|text, _| text.is_empty() || text.bytes().all(|b| b.is_ascii_digit()))
            })
        };
        let keepalive = numeric_input(settings.keepalive, 1., 3600., 5., window, cx);
        let transfers = numeric_input(settings.max_transfers, 1., 32., 1., window, cx);
        let attempts = numeric_input(settings.ssh_reconnect.attempts as i32, 1., 20., 1., window, cx);
        let initial_delay = numeric_input(
            settings.ssh_reconnect.initial_seconds as i32,
            1.,
            300.,
            1.,
            window,
            cx,
        );
        let max_delay = numeric_input(
            settings.ssh_reconnect.max_seconds as i32,
            1.,
            300.,
            1.,
            window,
            cx,
        );
        let terminal_shell = input(settings.terminal_shell.clone(), window, cx);
        let local_home = input(settings.local_home.clone(), window, cx);
        crate::i18n::placeholder(&terminal_shell, "留空自动检测系统默认 Shell", window, cx);
        crate::i18n::placeholder(&local_home, "留空默认使用用户主目录 (~)", window, cx);
        let scrollback_lines = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(settings.terminal_scrollback_lines.to_string())
                .min(500.)
                .max(100_000.)
                .step(500.)
                .validate(|text, _| text.is_empty() || text.bytes().all(|b| b.is_ascii_digit()))
        });
        let available_shells = kun_terminal::available_local_shells();
        for field in [&scrollback_lines, &terminal_shell, &local_home] {
            cx.subscribe_in(field, window, |app, _, event, window, cx| match event {
                InputEvent::PressEnter { .. } | InputEvent::Blur => {
                    app.save_terminal_text_edits(window, cx)
                }
                InputEvent::Change => {
                    app.preferences.terminal_error = None;
                    app.preferences.terminal_autosave = Some(delayed_save(
                        window,
                        cx,
                        KunTerminalApp::save_terminal_text_edits,
                    ));
                    cx.notify();
                }
                _ => {}
            })
            .detach();
        }
        let mut minimum = cx.global::<History>().frequency_min;
        let frequency_min = cx.new(|cx| {
            cx.observe_global_in::<History>(window, move |input: &mut InputState, window, cx| {
                let saved = cx.global::<History>().frequency_min;
                if saved != minimum {
                    // Sync the drawer and other windows without replacing an in-progress edit.
                    if input.value().parse::<usize>() == Ok(minimum) {
                        input.set_value(saved.to_string(), window, cx);
                    }
                    minimum = saved;
                }
            })
            .detach();
            InputState::new(window, cx)
                .default_value(minimum.to_string())
                .min(1.)
                .max(History::MAX_ENTRIES as f64)
                .step(1.)
                .validate(|text, _| text.is_empty() || text.bytes().all(|b| b.is_ascii_digit()))
        });
        cx.subscribe_in(
            &frequency_min,
            window,
            |app, input, event, window, cx| match event {
                InputEvent::Change => {
                    app.preferences.frequency_autosave = (!input.read(cx).value().is_empty())
                        .then(|| delayed_save(window, cx, KunTerminalApp::save_frequency_min));
                }
                InputEvent::Blur | InputEvent::PressEnter { .. } => {
                    app.save_frequency_min(window, cx);
                }
                _ => {}
            },
        )
        .detach();
        for field in [
            &keepalive,
            &transfers,
            &attempts,
            &initial_delay,
            &max_delay,
        ] {
            cx.subscribe_in(
                field,
                window,
                move |app, _, event, window, cx| match event {
                    InputEvent::PressEnter { .. } | InputEvent::Blur => {
                        app.save_connection_edits(window, cx)
                    }
                    InputEvent::Change => {
                        app.preferences.connection_error = None;
                        app.preferences.connection_autosave = Some(delayed_save(
                            window,
                            cx,
                            KunTerminalApp::save_connection_edits,
                        ));
                        cx.notify();
                    }
                    _ => {}
                },
            )
            .detach();
        }
        let mcp_http_port = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(settings.mcp_http_port.to_string())
                .placeholder("39178")
                .validate(|text, _| text.len() <= 5 && text.bytes().all(|b| b.is_ascii_digit()))
        });
        cx.subscribe_in(&mcp_http_port, window, |app, input, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                let raw = input.read(cx).value().to_string();
                if let Ok(port) = raw.trim().parse::<u16>()
                    && port >= 1024
                {
                    app.set_mcp_http_port(port, window, cx);
                } else {
                    let current = cx.global::<super::mcp::State>().http_port;
                    input.update(cx, |s, cx| s.set_value(current.to_string(), window, cx));
                }
            }
        })
        .detach();
        let mcp_http_origin = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(crate::app::mcp::t(
                    "http://localhost:3000",
                    "http://localhost:3000",
                ))
        });
        cx.subscribe_in(&mcp_http_origin, window, |app, input, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                let value = input.read(cx).value().to_string();
                if app.add_mcp_http_origin(value, window, cx) {
                    input.update(cx, |s, cx| s.set_value("", window, cx));
                }
            }
        })
        .detach();
        let mcp_cfg_client_name = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(crate::app::mcp::t(
                    "例如 Codex / Claude Code（留空自动识别）",
                    "e.g. Codex / Claude Code (auto if empty)",
                ))
                .validate(|text, _| text.chars().count() <= 48 && !text.chars().any(char::is_control))
        });
        cx.subscribe_in(
            &mcp_cfg_client_name,
            window,
            |app, input, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    let value = input.read(cx).value().to_string();
                    app.set_mcp_cfg_client_name(value, cx);
                }
            },
        )
        .detach();
        Self {
            diagnostics: super::diagnostics::Center::new(settings, window, cx),
            shortcuts: super::shortcuts::ShortcutsUi::new(cx),
            keepalive,
            attempts,
            initial_delay,
            max_delay,
            transfers,
            frequency_min,
            scrollback_lines,
            terminal_shell,
            local_home,
            available_shells,
            terminal_autosave: None,
            terminal_error: None,
            mcp_http_port,
            mcp_http_origin,
            mcp_cfg_client_name,
            frequency_autosave: None,
            connection_autosave: None,
            connection_error: None,
            font: None,
            font_scan: None,
            font_autosave: None,
            daemon_status: DaemonStatus::default(),
            daemon_stopping: false,
            daemon_error: None,
            daemon_probe: None,
            error: None,
            font_license: None,
        }
    }
}

impl KunTerminalApp {
    pub(crate) fn set_auto_reconnect(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let mut settings = self.config_info.state.settings.clone();
        settings.ssh_reconnect.enabled = enabled;
        self.save_preferences(settings, &["sshReconnect"], cx);
    }

    pub(crate) fn copy_config_path(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.config_info.path.display().to_string();
        cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(path));
        window.push_notification(
            crate::views::controls::notice_notification(
                crate::i18n::tr("已复制配置文件路径"),
                cx,
            ),
            cx,
        );
    }

    pub(crate) fn open_config_dir(&mut self, cx: &mut Context<Self>) {
        cx.reveal_path(&self.config_info.path);
    }

    pub(crate) fn show_font_license(&mut self, index: Option<usize>, cx: &mut Context<Self>) {
        self.preferences.font_license = index;
        cx.notify();
    }

    // Persist each independent valid edit, even if another input is unfinished.
    // An inconsistent pair of delays stays local until both values are valid.
    fn connection_edits(&self, cx: &App) -> (Settings, Vec<&'static str>, Option<&'static str>) {
        let previous = &self.config_info.state.settings;
        let mut settings = previous.clone();
        let mut fields = Vec::new();
        let mut error = None;
        let inputs = &self.preferences;
        let number = |input: &Entity<InputState>| input.read(cx).value().trim().parse::<i32>();
        for (input, field, saved) in [
            (&inputs.keepalive, "keepalive", &mut settings.keepalive),
            (
                &inputs.transfers,
                "maxTransfers",
                &mut settings.max_transfers,
            ),
        ] {
            match number(input) {
                Ok(value) if value > 0 => {
                    if value != *saved {
                        *saved = value;
                        fields.push(field);
                    }
                }
                _ => error = Some("SSH 心跳间隔和最大并行传输数必须为正整数。"),
            }
        }
        let reconnect = &mut settings.ssh_reconnect;
        let range = "重试次数须为 1–20，间隔须为 1–300 秒。";
        if let Ok(attempts @ 1..=20) = number(&inputs.attempts) {
            reconnect.attempts = attempts as u32;
        } else {
            error.get_or_insert(range);
        }
        match (number(&inputs.initial_delay), number(&inputs.max_delay)) {
            (Ok(initial @ 1..=300), Ok(max @ 1..=300)) if initial <= max => {
                reconnect.initial_seconds = initial as u32;
                reconnect.max_seconds = max as u32;
            }
            (Ok(1..=300), Ok(1..=300)) => {
                error.get_or_insert("最大间隔不能小于初始间隔。");
            }
            _ => {
                error.get_or_insert(range);
            }
        }
        if *reconnect != previous.ssh_reconnect {
            fields.push("sshReconnect");
        }
        (settings, fields, error)
    }

    // Closing the window or quitting can drop a pending timer before Blur.
    fn flush_preference_edits(&mut self, cx: &mut App) {
        if self.preferences.frequency_autosave.take().is_some() {
            self.persist_frequency_min(cx);
        }
        if self.preferences.connection_autosave.take().is_some() {
            let (settings, fields, _) = self.connection_edits(cx);
            if !fields.is_empty()
                && let Ok(saved) = self.config_store.save_preferences(&settings, &fields)
            {
                cx.set_global(ConnectionPreferences::from(&saved));
            }
        }
        if self.preferences.terminal_autosave.take().is_some() {
            let (settings, fields, _) = self.terminal_text_edits(cx);
            if !fields.is_empty()
                && let Ok(saved) = self.config_store.save_preferences(&settings, &fields)
            {
                cx.set_global(TerminalPreferences::from_settings(&saved));
            }
        }
        if self.preferences.font_autosave.take().is_some()
            && let Some(font) = &self.preferences.font
            && font.is_custom(cx)
        {
            let mut settings = self.config_info.state.settings.clone();
            settings.terminal_font_family = font.value(cx);
            let _ = self
                .config_store
                .save_preferences(&settings, &["terminalFontFamily"]);
        }
    }

    fn persist_frequency_min(&self, cx: &mut App) {
        let value = self.preferences.frequency_min.read(cx).value();
        if let Ok(minimum) = value.parse::<usize>()
            && minimum != cx.global::<History>().frequency_min
        {
            cx.global_mut::<History>().set_frequency_min(minimum);
        }
    }

    fn save_frequency_min(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.preferences.frequency_autosave = None;
        let input = &self.preferences.frequency_min;
        self.persist_frequency_min(cx);
        let saved = cx.global::<History>().frequency_min.to_string();
        if input.read(cx).value() != saved {
            input.update(cx, |input, cx| input.set_value(saved, window, cx));
        }
    }

    fn save_connection_edits(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.preferences.connection_autosave = None;
        let (settings, fields, error) = self.connection_edits(cx);
        self.preferences.connection_error = error;
        if !fields.is_empty() {
            if !self.save_preferences(settings, &fields, cx) {
                self.preferences.connection_error = Some("自动保存失败，按回车重试。");
            } else if fields.contains(&"maxTransfers") {
                self.start_sftp_transfers(window, cx);
            }
        }
        cx.notify();
    }

    pub(crate) fn set_terminal_font_size(&mut self, size: f32, cx: &mut Context<Self>) {
        let mut settings = self.config_info.state.settings.clone();
        settings.terminal_font_size = (size.round() as i32).clamp(10, 32);
        if settings.terminal_font_size != self.config_info.state.settings.terminal_font_size {
            self.save_preferences(settings, &["terminalFontSize"], cx);
        }
    }

    pub(crate) fn set_terminal_line_height_percent(
        &mut self,
        percent: u16,
        cx: &mut Context<Self>,
    ) {
        let mut settings = self.config_info.state.settings.clone();
        settings.terminal_line_height_percent = percent.clamp(100, 200);
        if settings.terminal_line_height_percent
            != self.config_info.state.settings.terminal_line_height_percent
        {
            self.save_preferences(settings, &["terminalLineHeightPercent"], cx);
        }
    }

    pub(crate) fn set_terminal_cursor_style(
        &mut self,
        style: TerminalCursorStyle,
        cx: &mut Context<Self>,
    ) {
        let mut settings = self.config_info.state.settings.clone();
        settings.terminal_cursor_style = style;
        self.save_preferences(settings, &["terminalCursorStyle"], cx);
    }

    pub(crate) fn set_terminal_cursor_blink(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let mut settings = self.config_info.state.settings.clone();
        settings.terminal_cursor_blink = enabled;
        self.save_preferences(settings, &["terminalCursorBlink"], cx);
    }

    pub(crate) fn set_terminal_theme(&mut self, theme_id: String, cx: &mut Context<Self>) {
        let mut settings = self.config_info.state.settings.clone();
        settings.terminal_theme = theme_id.trim().to_owned();
        self.save_preferences(settings, &["terminalTheme"], cx);
    }

    pub(crate) fn set_terminal_copy_on_select(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let mut settings = self.config_info.state.settings.clone();
        settings.terminal_copy_on_select = enabled;
        self.save_preferences(settings, &["terminalCopyOnSelect"], cx);
    }

    pub(crate) fn set_terminal_right_click_action(
        &mut self,
        action: TerminalRightClickAction,
        cx: &mut Context<Self>,
    ) {
        let mut settings = self.config_info.state.settings.clone();
        settings.terminal_right_click_action = action;
        self.save_preferences(settings, &["terminalRightClickAction"], cx);
    }

    pub(crate) fn set_terminal_confirm_multiline_paste(
        &mut self,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        let mut settings = self.config_info.state.settings.clone();
        settings.terminal_confirm_multiline_paste = enabled;
        self.save_preferences(settings, &["terminalConfirmMultilinePaste"], cx);
    }

    pub(crate) fn set_terminal_selection_ask_ai(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let mut settings = self.config_info.state.settings.clone();
        settings.terminal_selection_ask_ai = enabled;
        self.save_preferences(settings, &["terminalSelectionAskAi"], cx);
    }

    pub(crate) fn set_terminal_option_as_meta(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let mut settings = self.config_info.state.settings.clone();
        settings.terminal_option_as_meta = enabled;
        self.save_preferences(settings, &["terminalOptionAsMeta"], cx);
    }

    pub(crate) fn set_terminal_bell(&mut self, bell: TerminalBellMode, cx: &mut Context<Self>) {
        let mut settings = self.config_info.state.settings.clone();
        settings.terminal_bell = bell;
        self.save_preferences(settings, &["terminalBell"], cx);
    }

    pub(crate) fn set_terminal_scrollback_lines(
        &mut self,
        lines: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let lines = lines.clamp(500, 100_000);
        let mut settings = self.config_info.state.settings.clone();
        settings.terminal_scrollback_lines = lines;
        self.preferences.terminal_autosave = None;
        self.preferences.terminal_error = None;
        if self.save_preferences(settings, &["terminalScrollbackLines"], cx) {
            self.preferences
                .scrollback_lines
                .update(cx, |input, cx| input.set_value(lines.to_string(), window, cx));
        }
    }

    pub(crate) fn set_terminal_shell(
        &mut self,
        shell: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let trimmed = shell.trim().to_owned();
        let mut settings = self.config_info.state.settings.clone();
        settings.terminal_shell = trimmed.clone();
        self.preferences.terminal_autosave = None;
        if self.save_preferences(settings, &["terminalShell"], cx) {
            self.preferences
                .terminal_shell
                .update(cx, |input, cx| input.set_value(trimmed, window, cx));
        }
    }

    pub(crate) fn set_local_home(
        &mut self,
        dir: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let trimmed = dir.trim().to_owned();
        let mut settings = self.config_info.state.settings.clone();
        settings.local_home = trimmed.clone();
        self.preferences.terminal_autosave = None;
        if self.save_preferences(settings, &["localHome"], cx) {
            self.preferences
                .local_home
                .update(cx, |input, cx| input.set_value(trimmed, window, cx));
        }
    }

    pub(crate) fn pick_local_home(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let selection = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(crate::i18n::tr("选择本地终端启动目录").into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = selection.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let value = path.to_string_lossy().into_owned();
            let _ = this.update_in(cx, |app, window, cx| {
                app.set_local_home(value, window, cx);
            });
        })
        .detach();
    }

    fn terminal_text_edits(&self, cx: &App) -> (Settings, Vec<&'static str>, Option<&'static str>) {
        let previous = &self.config_info.state.settings;
        let mut settings = previous.clone();
        let mut fields = Vec::new();
        let mut error = None;
        let raw_lines = self.preferences.scrollback_lines.read(cx).value();
        match raw_lines.trim().parse::<u32>() {
            Ok(lines @ 500..=100_000) => {
                if lines != previous.terminal_scrollback_lines {
                    settings.terminal_scrollback_lines = lines;
                    fields.push("terminalScrollbackLines");
                }
            }
            _ => error = Some("回滚缓冲区行数须为 500–100000 之间的整数。"),
        }
        let shell = self.preferences.terminal_shell.read(cx).value().trim().to_owned();
        if shell != previous.terminal_shell {
            settings.terminal_shell = shell;
            fields.push("terminalShell");
        }
        let home = self.preferences.local_home.read(cx).value().trim().to_owned();
        if home != previous.local_home {
            settings.local_home = home;
            fields.push("localHome");
        }
        (settings, fields, error)
    }

    fn save_terminal_text_edits(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.preferences.terminal_autosave = None;
        let (settings, fields, error) = self.terminal_text_edits(cx);
        self.preferences.terminal_error = error;
        if !fields.is_empty() && !self.save_preferences(settings, &fields, cx) {
            self.preferences.terminal_error = Some("自动保存失败，按回车重试。");
        }
        cx.notify();
    }

    pub(crate) fn set_language(&mut self, language: &str, cx: &mut Context<Self>) {
        let mut settings = self.config_info.state.settings.clone();
        settings.language = language.into();
        self.save_preferences(settings, &["language"], cx);
    }

    pub(crate) fn set_animations(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let mut settings = self.config_info.state.settings.clone();
        settings.enable_animate = enabled;
        self.save_preferences(settings, &["enableAnimate"], cx);
    }

    pub(crate) fn refresh_daemon_status(&mut self, cx: &mut Context<Self>) {
        let dir = self.config_store.config_dir().join("run");
        let work = cx
            .background_executor()
            .spawn(async move { DaemonBackend::status(&dir) });
        self.preferences.daemon_probe = Some(cx.spawn(async move |this, cx| {
            let status = work.await;
            let _ = this.update(cx, |app, cx| {
                app.preferences.daemon_status = status;
                cx.notify();
            });
        }));
    }

    pub(crate) fn set_background_session_service(
        &mut self,
        enabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut settings = self.config_info.state.settings.clone();
        if settings.background_session_service == enabled {
            return;
        }
        settings.background_session_service = enabled;
        if self.save_preferences(settings, &["backgroundSessionService"], cx) {
            self.preferences.daemon_error = None;
            let message = if enabled != self.backend.is_daemon() {
                crate::i18n::tr("已保存，重启应用后生效。")
            } else {
                crate::i18n::tr("已保存")
            };
            window.push_notification(crate::views::controls::notice_notification(message, cx), cx);
            self.refresh_daemon_status(cx);
        }
    }

    pub(crate) fn stop_background_session_service(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.preferences.daemon_stopping {
            return;
        }
        self.preferences.daemon_stopping = true;
        self.preferences.daemon_error = None;
        cx.notify();
        let dir = self.config_store.config_dir().join("run");
        let work = cx
            .background_executor()
            .spawn(async move { DaemonBackend::shutdown(&dir) });
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |app, window, cx| {
                app.preferences.daemon_stopping = false;
                match result {
                    Ok(true) => {
                        app.preferences.daemon_status = DaemonStatus::default();
                        app.preferences.daemon_error = None;
                        ConnectedProfiles::refresh(cx);
                        window.push_notification(
                            crate::views::controls::notice_notification(
                                crate::i18n::tr("已停止后台会话服务"),
                                cx,
                            ),
                            cx,
                        );
                    }
                    Ok(false) => {
                        app.preferences.daemon_status = DaemonStatus::default();
                        app.preferences.daemon_error = None;
                        window.push_notification(
                            crate::views::controls::notice_notification(
                                crate::i18n::tr("当前没有运行中的后台会话服务"),
                                cx,
                            ),
                            cx,
                        );
                    }
                    Err(err) => {
                        let detail = err.to_string();
                        app.preferences.daemon_error =
                            Some(Timed::new(detail.clone(), cx, |app| {
                                app.preferences.daemon_error = None;
                            }));
                        let message = crate::i18n::Message::Failure("停止后台服务失败。", detail);
                        window.push_notification(
                            crate::views::controls::error_notification(message.text(), cx),
                            cx,
                        );
                        app.refresh_daemon_status(cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn save_preferences(
        &mut self,
        settings: Settings,
        fields: &[&str],
        cx: &mut Context<Self>,
    ) -> bool {
        match self.config_store.save_preferences(&settings, fields) {
            Ok(settings) => {
                if fields
                    .iter()
                    .any(|key| matches!(*key, "keepalive" | "maxTransfers" | "sshReconnect"))
                {
                    cx.set_global(ConnectionPreferences::from(&settings));
                }
                crate::i18n::set_language(&settings.language, cx);
                if cx.global::<Appearance>().animate != settings.enable_animate {
                    cx.global_mut::<Appearance>().animate = settings.enable_animate;
                    Appearance::apply_motion(settings.enable_animate, cx);
                    cx.refresh_windows();
                }
                self.terminal_workspace.update(cx, |ws, cx| {
                    ws.set_font_family(&settings.terminal_font_family, cx);
                    ws.set_font_size(settings.terminal_font_size as f32, cx);
                });
                if let Some(terminal) = &self.ide.terminal {
                    terminal.update(cx, |view, cx| {
                        view.set_font_family(&settings.terminal_font_family, cx);
                        view.set_font_size(settings.terminal_font_size as f32, cx);
                    });
                }
                cx.set_global(TerminalPreferences::from_settings(&settings));
                let keybindings = fields
                    .contains(&"keybindings")
                    .then(|| settings.keybindings.clone());
                self.config_info.state.settings = settings;
                if let Some(keybindings) = keybindings {
                    super::actions::apply_shortcut_overrides(cx, &keybindings);
                }
                self.config_info.loaded_from_disk = true;
                self.preferences.error = None;
                cx.notify();
                true
            }
            Err(err) => {
                self.preferences.error = Some(FormError::Operation(Timed::new(
                    err.to_string(),
                    cx,
                    |app| {
                        app.preferences.error = None;
                    },
                )));
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{MainTab, ai_settings::AiProviders, connections::ConnectionAction};
    use crate::persistence::DesktopRuntime;
    use gpui_kit::{TestAppContext, VisualTestContext, base::Root, px, size, test::TestWindowExt};
    use kun_core::ConfigStore;
    use kun_proto::Connection;

    pub(super) fn preferences_window<'a>(
        cx: &'a mut TestAppContext,
        store: &ConfigStore,
    ) -> (Entity<KunTerminalApp>, &'a mut VisualTestContext) {
        cx.update(|app| {
            app.set_global(DesktopRuntime::with_config(store.clone()));
            app.set_global(AiProviders::default());
            gpui_kit::init(app);
        });
        let mut holder = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let app = cx.new(|cx| {
                let mut app = KunTerminalApp::new(None, None, window, cx);
                app.current_tab = MainTab::Settings;
                app
            });
            holder = Some(app.clone());
            cx.set_reduce_motion(true);
            Root::new(app, window, cx)
        });
        let app = holder.unwrap();
        cx.simulate_resize(size(px(1260.), px(950.)));
        (app, cx)
    }

    #[gpui_kit::test]
    fn mcp_settings_toggle_and_copy_stdio_config(cx: &mut TestAppContext) {
        use crate::app::mcp::State;
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("config.json"));
        let (app, cx) = preferences_window(cx, &store);
        let endpoint = dir.path().join("run/mcp.json");
        cx.update(|window, cx| {
            assert!(!cx.global::<State>().enabled);
            assert!(!endpoint.exists());
            window.render_frame(cx);
            window.click("settings-tab-4", cx);
            window.render_frame(cx);
            assert_eq!(
                app.read(cx).settings_tab,
                crate::views::settings::SettingsTab::Mcp
            );
            window.click("mcp-copy", cx);
            let text = cx.read_from_clipboard().unwrap().text().unwrap();
            let config: serde_json::Value = serde_json::from_str(&text).unwrap();
            let entry = &config["mcpServers"]["kunterminal"];
            assert_eq!(entry["args"], serde_json::json!(["--mcp-stdio"]));
            assert!(std::path::Path::new(entry["command"].as_str().unwrap()).is_absolute());
            assert_eq!(entry.as_object().unwrap().len(), 2);
            window.click("mcp-copy-codex", cx);
            let toml = cx.read_from_clipboard().unwrap().text().unwrap();
            assert!(toml.starts_with("[mcp_servers.kunterminal]"));
            assert!(toml.contains("tool_timeout_sec = 300"));
            assert!(toml.contains(&format!("command = {}", entry["command"])));
            assert!(toml.contains(r#"args = ["--mcp-stdio"]"#));
            window.click("mcp-enabled", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            assert!(store.load_readonly().state.settings.mcp_enabled);
            assert!(cx.global::<State>().service.is_some());
            assert!(endpoint.exists());
            assert!(!dir.path().join("run/core.json").exists());
            window.render_frame(cx);
            window.click("mcp-allow-all-commands", cx);
        });
        cx.run_until_parked();
        assert!(cx.has_pending_prompt());
        cx.simulate_prompt_answer(crate::app::mcp::t("全部允许", "Allow all"));
        cx.run_until_parked();
        cx.update(|window, cx| {
            assert!(store.load_readonly().state.settings.mcp_allow_all_commands);
            assert!(cx.global::<State>().allow_all_commands);
            kun_core::call_logs::append(
                store.config_dir(),
                kun_core::call_logs::CallLogKind::Mcp,
                kun_core::call_logs::CallLogEntry {
                    id: "mcp-test-1".into(),
                    trace_id: Some("S-TEST1234".into()),
                    created_at_ms: jiff::Timestamp::now().as_millisecond(),
                    host: "prod".into(),
                    action: "list_servers".into(),
                    summary: "Listed shared servers".into(),
                    status: kun_core::call_logs::CallLogStatus::Success,
                    duration_ms: 12,
                    client: "Codex".into(),
                    model: None,
                    switched_user: None,
                    raw_status: Some("OK".into()),
                    transport: Some("stdio".into()),
                    queue_wait_ms: None,
                },
                store.load_call_log_retention(),
            )
            .unwrap();
            window.render_frame(cx);
            window.click("mcp-allow-all-commands", cx);
            window.render_frame(cx);
            window.click("mcp-enabled", cx);
            window.render_frame(cx);
            window.scroll(
                "mcp-enabled",
                gpui_kit::ScrollDelta::Lines(gpui_kit::point(0., -300.)),
                cx,
            );
            window.render_frame(cx);
            window.click("mcp-open-call-logs", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.render_frame(cx);
            assert_eq!(
                app.read(cx).settings_tab,
                crate::views::settings::SettingsTab::Diagnostics
            );
            assert_eq!(
                app.read(cx).preferences.diagnostics.tab,
                crate::app::diagnostics::DiagnosticsTab::McpLogs
            );
            assert!(window.find("call-log-row-0").visible());
        });
        assert!(!endpoint.exists());
        assert!(!store.load_readonly().state.settings.mcp_enabled);
        assert!(!store.load_readonly().state.settings.mcp_allow_all_commands);
    }

    #[gpui_kit::test]
    fn mcp_settings_bulk_grant_and_revoke_connections(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("config.json"));
        for id in ["a", "b"] {
            store
                .save_connection(Connection {
                    id: id.into(),
                    name: id.into(),
                    host: format!("{id}.invalid"),
                    protocol: "ssh".into(),
                    username: "ops".into(),
                    ..Default::default()
                })
                .unwrap();
        }
        let (first, cx) = preferences_window(cx, &store);
        let mut second = None;
        let (_, other) = cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| {
                let mut app = KunTerminalApp::new(None, None, window, cx);
                app.current_tab = MainTab::Settings;
                app
            });
            second = Some(view.clone());
            Root::new(view, window, cx)
        });
        let mut other = other.clone();
        let second = second.unwrap();
        other.simulate_resize(size(px(1260.), px(950.)));
        let access = || {
            let state = store.load_readonly().state;
            ["a", "b"].map(|id| {
                state
                    .connections
                    .iter()
                    .find(|c| c.id == id)
                    .unwrap()
                    .mcp_allowed
            })
        };
        assert_eq!(access(), [false, false]);
        cx.update(|window, cx| {
            window.render_frame(cx);
            window.click("settings-tab-4", cx);
            window.render_frame(cx);
            window.click("mcp-allow-all", cx);
        });
        cx.run_until_parked();
        assert_eq!(access(), [true, true]);
        other.update(|_, cx| {
            assert!(
                second
                    .read(cx)
                    .config_info
                    .state
                    .connections
                    .iter()
                    .all(|c| c.mcp_allowed)
            );
        });
        // A profile just saved outside this window's snapshot must be covered
        // too, even before the UI receives the next list notification.
        store
            .save_connection(Connection {
                id: "c".into(),
                name: "C".into(),
                host: "c.invalid".into(),
                protocol: "ssh".into(),
                username: "ops".into(),
                ..Default::default()
            })
            .unwrap();
        store
            .apply_connection_change(&kun_core::ConnectionChange::Mcp(vec!["c".into()], true))
            .unwrap();
        other.update(|window, cx| {
            window.render_frame(cx);
            window.click("settings-tab-4", cx);
            window.render_frame(cx);
            window.click("mcp-revoke-all", cx);
        });
        cx.run_until_parked();
        assert_eq!(access(), [false, false]);
        assert!(
            store
                .load_readonly()
                .state
                .connections
                .iter()
                .all(|c| !c.mcp_allowed)
        );
        cx.update(|_, cx| {
            for app in [&first, &second] {
                let rows = &app.read(cx).config_info.state.connections;
                assert_eq!(rows.len(), 3);
                assert!(rows.iter().all(|c| !c.mcp_allowed));
            }
        });
    }

    #[gpui_kit::test]
    fn mcp_scope_and_policy_persist_and_sync_across_windows(cx: &mut TestAppContext) {
        use crate::app::mcp::{State, t};
        use kun_proto::McpPolicy;

        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("config.json"));
        let save = |id: &str| {
            store
                .save_connection(Connection {
                    id: id.into(),
                    name: id.into(),
                    host: format!("{id}.invalid"),
                    protocol: "ssh".into(),
                    username: "ops".into(),
                    ..Default::default()
                })
                .unwrap();
        };
        save("manual");
        save("private");
        store
            .apply_connection_change(&kun_core::ConnectionChange::Mcp(
                vec!["manual".into()],
                true,
            ))
            .unwrap();
        let (first, cx) = preferences_window(cx, &store);
        let mut second = None;
        let (_, other) = cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| {
                let mut app = KunTerminalApp::new(None, None, window, cx);
                app.current_tab = MainTab::Settings;
                app
            });
            second = Some(view.clone());
            Root::new(view, window, cx)
        });
        let mut other = other.clone();
        let second = second.unwrap();
        other.simulate_resize(size(px(1260.), px(950.)));
        let click = |cx: &mut VisualTestContext, id: &'static str| {
            cx.update(|window, cx| {
                window.render_frame(cx);
                window.click(id, cx);
            });
            cx.run_until_parked();
        };
        let verify = |cx: &mut VisualTestContext, policy, all_ssh| {
            let saved = store.load_readonly().state.settings;
            assert_eq!(saved.mcp_policy, policy);
            assert_eq!(saved.mcp_allow_all_ssh, all_ssh);
            assert!(!saved.mcp_enabled);
            cx.update(|_, cx| {
                assert_eq!(cx.global::<State>().policy, policy);
                assert_eq!(cx.global::<State>().allow_all_ssh, all_ssh);
                for app in [&first, &second] {
                    let settings = &app.read(cx).config_info.state.settings;
                    assert_eq!(settings.mcp_allow_all_ssh, all_ssh);
                    assert_eq!(settings.mcp_policy, policy);
                }
            });
        };
        verify(cx, McpPolicy::Standard, false);
        click(cx, "settings-tab-4");
        click(&mut other, "settings-tab-4");
        click(cx, "mcp-allow-all-ssh");
        verify(cx, McpPolicy::Standard, true);
        save("added-later");
        let shared = || {
            let state = store.load_readonly().state;
            state
                .connections
                .iter()
                .filter(|row| kun_core::mcp::shared(row, &state.settings))
                .map(|row| row.name.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(shared().len(), 3);
        click(&mut other, "mcp-policy-strict");
        verify(cx, McpPolicy::Strict, true);
        click(&mut other, "mcp-allow-all-ssh");
        verify(cx, McpPolicy::Strict, false);
        assert_eq!(shared(), ["manual"]);
        click(cx, "mcp-policy-open");
        assert!(cx.has_pending_prompt());
        cx.simulate_prompt_answer(t("取消", "Cancel"));
        cx.run_until_parked();
        verify(cx, McpPolicy::Strict, false);
        click(cx, "mcp-policy-open");
        // The other window changed the policy while the warning was visible.
        click(&mut other, "mcp-policy-standard");
        cx.simulate_prompt_answer(t("启用放开模式", "Enable open mode"));
        cx.run_until_parked();
        verify(cx, McpPolicy::Standard, false);
        click(cx, "mcp-policy-open");
        cx.simulate_prompt_answer(t("启用放开模式", "Enable open mode"));
        cx.run_until_parked();
        verify(cx, McpPolicy::Open, false);
        assert_eq!(shared(), ["manual"]);
        click(cx, "mcp-policy-open");
        assert!(!cx.has_pending_prompt());
        click(&mut other, "mcp-policy-standard");
        verify(cx, McpPolicy::Standard, false);
    }

    #[gpui_kit::test]
    fn settings_header_stays_compact_across_window_sizes(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("config.json"));
        let (_app, cx) = preferences_window(cx, &store);
        for (width, height) in [(1260., 950.), (860., 520.)] {
            cx.simulate_resize(size(px(width), px(height)));
            cx.update(|window, cx| {
                window.render_frame(cx);
                let header = window.find("settings-header").bounds();
                assert_eq!(header.size.height, px(40.));
                assert!(window.find("settings-tab-0").bounds().top() >= header.bottom());
            });
        }
    }

    #[gpui_kit::test]
    fn general_edits_save_automatically_without_resetting_inputs(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("config.json"));
        let (app, cx) = preferences_window(cx, &store);
        cx.update(|window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("interface-animations").is_some());
            assert!(window.try_find("save-preferences").is_none());
            let field = app.read(cx).preferences.keepalive.clone();
            field.update(cx, |input, cx| input.replace_all("6", window, cx));
        });
        cx.executor().advance_clock(Duration::from_millis(200));
        cx.update(|window, cx| {
            let field = app.read(cx).preferences.keepalive.clone();
            field.update(cx, |input, cx| input.replace_all("060", window, cx));
        });
        cx.executor().advance_clock(Duration::from_millis(200));
        assert_eq!(store.load_readonly().state.settings.keepalive, 45);
        cx.executor().advance_clock(AUTOSAVE_DELAY);
        assert_eq!(store.load_readonly().state.settings.keepalive, 60);
        cx.update(|window, cx| {
            let fields = &app.read(cx).preferences;
            assert_eq!(fields.keepalive.read(cx).value(), "060");
            let max_delay = fields.max_delay.clone();
            let transfers = fields.transfers.clone();
            max_delay.update(cx, |input, cx| input.replace_all("1", window, cx));
            transfers.update(cx, |input, cx| {
                input.replace_all("7", window, cx);
                cx.emit(InputEvent::Blur);
            });
        });
        let saved = store.load_readonly().state.settings;
        assert_eq!(saved.max_transfers, 7);
        assert_eq!(saved.ssh_reconnect.max_seconds, 30);
        cx.update(|window, cx| {
            let fields = &app.read(cx).preferences;
            assert_eq!(fields.connection_error, Some("最大间隔不能小于初始间隔。"));
            assert!(fields.connection_autosave.is_none());
            let max_delay = fields.max_delay.clone();
            max_delay.update(cx, |input, cx| input.replace_all("40", window, cx));
        });
        cx.update(|_, cx| {
            app.update(cx, |app, cx| app.flush_preference_edits(cx));
        });
        assert_eq!(
            store
                .load_readonly()
                .state
                .settings
                .ssh_reconnect
                .max_seconds,
            40
        );
    }

    #[gpui_kit::test]
    fn general_autosave_retries_after_a_write_failure(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let store = ConfigStore::at(path.clone());
        let (app, cx) = preferences_window(cx, &store);
        std::fs::write(&path, "broken").unwrap();
        cx.update(|window, cx| {
            let field = app.read(cx).preferences.transfers.clone();
            field.update(cx, |input, cx| input.replace_all("8", window, cx));
        });
        cx.executor().advance_clock(AUTOSAVE_DELAY);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "broken");
        std::fs::write(&path, "{}").unwrap();
        cx.update(|_, cx| {
            let fields = &app.read(cx).preferences;
            assert_eq!(fields.connection_error, Some("自动保存失败，按回车重试。"));
            let transfers = fields.transfers.clone();
            transfers.update(cx, |_, cx| {
                cx.emit(InputEvent::PressEnter {
                    secondary: false,
                    shift: false,
                });
            });
        });
        assert_eq!(store.load_readonly().state.settings.max_transfers, 8);
        cx.update(|_, cx| assert!(app.read(cx).preferences.connection_error.is_none()));
    }

    #[gpui_kit::test]
    fn validates_and_saves_backoff_and_per_host_override(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("config.json"));
        let profile = store
            .save_connection(Connection {
                id: "demo".into(),
                host: "test.invalid".into(),
                username: "demo".into(),
                name: "Demo".into(),
                ..Default::default()
            })
            .unwrap();
        let (app, cx) = preferences_window(cx, &store);
        cx.update(|window, cx| {
            window.render_frame(cx);
            app.update(cx, |app, cx| {
                app.set_auto_reconnect(true, cx);
                app.preferences
                    .attempts
                    .update(cx, |input, cx| input.set_value("0", window, cx));
                app.save_connection_edits(window, cx);
                assert!(app.preferences.connection_error.is_some());
                assert_eq!(
                    store.load_readonly().state.settings.ssh_reconnect.attempts,
                    5
                );
                app.preferences
                    .attempts
                    .update(cx, |input, cx| input.set_value("3", window, cx));
                app.save_connection_edits(window, cx);
                assert!(app.preferences.connection_error.is_none());
                app.current_tab = MainTab::Connections;
            });
        });
        let settings = store.load_readonly().state.settings;
        assert!(settings.ssh_reconnect.enabled);
        assert_eq!(settings.ssh_reconnect.attempts, 3);
        for (button, value) in [
            ("retry-off", Some(false)),
            ("retry-on", Some(true)),
            ("retry-inherit", None),
        ] {
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.handle_connection_action(
                        ConnectionAction::Edit(profile.id.clone()),
                        window,
                        cx,
                    )
                });
                window.render_frame(cx);
                window.click(button, cx);
                window.click("connection-save", cx);
            });
            assert_eq!(
                store.load_readonly().state.connections[0].auto_reconnect,
                value
            );
        }
    }

    #[gpui_kit::test]
    fn terminal_settings_page_persists_all_preferences_and_hides_console_footer(
        cx: &mut TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("config.json"));
        let (app, cx) = preferences_window(cx, &store);
        cx.simulate_resize(size(px(1260.), px(2400.)));
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.settings_tab = crate::views::settings::SettingsTab::Terminal;
                cx.notify();
            });
            window.render_frame(cx);
            assert!(window.find("terminal-live-preview").visible());
            assert!(window.try_find("console-footer-header").is_none());
            assert!(window.try_find("ssh-reconnect-params").is_none());

            window.click("line-height-inc-btn", cx);
            window.click("cursor-style-beam", cx);
            window.click("terminal-cursor-blink", cx);
            window.click("terminal-theme-tokyo-night", cx);
            window.click("terminal-copy-on-select", cx);
            window.click("right-click-menu", cx);
            window.click("terminal-confirm-multiline-paste", cx);
            window.click("terminal-selection-ask-ai", cx);
            window.click("terminal-option-as-meta", cx);
            window.click("scrollback-preset-25000", cx);
            window.click("terminal-bell-visual", cx);
            window.click("ssh-auto-reconnect", cx);
            window.render_frame(cx);
            assert!(window.find("ssh-reconnect-params").visible());
        });
        cx.run_until_parked();

        let saved = store.load_readonly().state.settings;
        assert_eq!(saved.terminal_line_height_percent, 130);
        assert_eq!(saved.terminal_cursor_style, TerminalCursorStyle::Beam);
        assert!(saved.terminal_cursor_blink);
        assert_eq!(saved.terminal_theme, "tokyo-night");
        assert!(!saved.terminal_copy_on_select);
        assert_eq!(saved.terminal_right_click_action, TerminalRightClickAction::Menu);
        assert!(saved.terminal_confirm_multiline_paste);
        assert!(!saved.terminal_selection_ask_ai);
        assert!(!saved.terminal_option_as_meta);
        assert_eq!(saved.terminal_scrollback_lines, 25_000);
        assert_eq!(saved.terminal_bell, TerminalBellMode::Visual);
        assert!(saved.ssh_reconnect.enabled);

        cx.update(|window, cx| {
            window.click("settings-tab-0", cx);
            window.render_frame(cx);
            assert!(window.find("basic-open-terminal-theme").visible());
            window.click("basic-open-terminal-theme", cx);
            window.render_frame(cx);
            assert_eq!(
                app.read(cx).settings_tab,
                crate::views::settings::SettingsTab::Terminal
            );

            window.click("settings-tab-6", cx);
            window.render_frame(cx);
            assert!(window.find("about-copy-config-path").visible());
            assert!(window.find("about-open-config-dir").visible());
            window.click("about-copy-config-path", cx);
            assert_eq!(
                cx.read_from_clipboard().and_then(|item| item.text()),
                Some(dir.path().join("config.json").display().to_string())
            );

            window.click("settings-tab-1", cx);
            window.render_frame(cx);
            let global = cx.global::<TerminalPreferences>();
            assert_eq!(global.line_height_percent, 130);
            assert_eq!(global.cursor_style, TerminalCursorStyle::Beam);
            assert_eq!(global.theme, "tokyo-night");
            assert_eq!(global.scrollback_lines, 25_000);
            window.click("terminal-theme-follow", cx);
            window.click("line-height-reset-btn", cx);
        });
        cx.run_until_parked();
        let reset = store.load_readonly().state.settings;
        assert!(reset.terminal_theme.is_empty());
        assert_eq!(reset.terminal_line_height_percent, 125);
    }
}
