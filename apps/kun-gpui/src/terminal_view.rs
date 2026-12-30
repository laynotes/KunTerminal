mod aliases;
mod command_capture;
mod command_run;
mod directory;
pub(crate) mod history;
mod interaction;
mod internal_script;
mod output;
mod prefs;
mod scrollbar;
mod selection_ai;

use std::ops::Range;
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_channel::Receiver;
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::menu::{ContextMenuExt, PopupMenuItem};
use gpui_kit::{
    App, BorderStyle, Bounds, ClipboardItem, Context, CursorStyle, Element, ElementId,
    ElementInputHandler, Entity, EntityInputHandler, FocusHandle, Focusable, Font, FontStyle,
    FontWeight, GlobalElementId, Hsla, KeyBinding, KeyDownEvent, LayoutId, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, NoAction, PaintQuad, Pixels, Point, PromptLevel,
    ShapedLine, SharedString, StrikethroughStyle, Style, TextAlign, TextRun, UTF16Selection,
    UnderlineStyle, Window, div, fill, outline, point, prelude::*, px, relative, size,
};
use kun_proto::{TerminalBellMode, TerminalRightClickAction};
use kun_terminal::{
    AlacrittyEngine, PtyEvent, TerminalCursorShape, TerminalEngine, TerminalPalette,
    TerminalSnapshot, TerminalTransport,
};

use crate::theme::{KunTheme, ThemeSkin, hsla_from_terminal_rgb, hsla_from_terminal_rgb_alpha};
pub(crate) use aliases::{AfterInject, AliasStateChanged};
pub(crate) use command_capture::CapturedCommand;
use command_capture::CommandCapture;
pub(crate) use command_run::{SwitchPlan, resolve_switch, su_target, valid_su_user, validate_step};
pub(crate) use directory::directory_command;
use interaction::TerminalSearch;
pub(crate) use output::{BackgroundOutput, DetectedPortEvent};
pub(crate) use prefs::TerminalPreferences;
pub(crate) use selection_ai::AskAiSelection;

const TERMINAL_KEY_CONTEXT: &str = "TerminalView";

pub(crate) fn key_bindings() -> [KeyBinding; 2] {
    // Let the terminal's key handler receive Tab before the root can move focus.
    [
        KeyBinding::new("tab", NoAction, Some(TERMINAL_KEY_CONTEXT)),
        KeyBinding::new("shift-tab", NoAction, Some(TERMINAL_KEY_CONTEXT)),
    ]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalSessionStatus {
    Connecting,
    Active,
    Closed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OpenTerminalPath {
    pub session_id: String,
    pub path: String,
    pub line: Option<u32>,
    pub column: Option<u32>,
}

impl gpui_kit::EventEmitter<OpenTerminalPath> for TerminalView {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GridCellPoint {
    pub col: usize,
    pub row: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalSelection {
    pub anchor: GridCellPoint,
    pub head: GridCellPoint,
}

impl TerminalSelection {
    pub fn ordered(self) -> (GridCellPoint, GridCellPoint) {
        if (self.anchor.row, self.anchor.col) <= (self.head.row, self.head.col) {
            (self.anchor, self.head)
        } else {
            (self.head, self.anchor)
        }
    }
}

type FirstLayout = Box<dyn FnOnce(u16, u16, &mut Window, &mut App)>;

pub struct TerminalView {
    pub session_id: String,
    pub pane_id: String,
    pub connection_id: Option<String>,
    pub title: SharedString,
    pub status: TerminalSessionStatus,
    pub(crate) exit_reason: Option<String>,
    pub focus_handle: FocusHandle,
    engine: AlacrittyEngine,
    output: output::TerminalOutput,
    on_first_layout: Option<FirstLayout>,
    pending_local_input: Option<Vec<u8>>,
    transport: Arc<dyn TerminalTransport>,
    close_on_drop: Option<Arc<dyn kun_core::SessionBackend>>,
    theme_skin: ThemeSkin,
    font_size: f32,
    font_family: Option<SharedString>,
    preferred_font_family: String,
    prefs: TerminalPreferences,
    cursor_blink_visible: bool,
    cursor_blink_task: Option<gpui_kit::Task<()>>,
    bell_flash: Option<crate::feedback::Timed<()>>,
    last_bell_sound: Option<Instant>,
    selection: Option<TerminalSelection>,
    selection_offer: Option<String>,
    drag_anchor: Option<GridCellPoint>,
    ime_marked_text: String,
    last_bounds: Option<Bounds<Pixels>>,
    cell_width: Pixels,
    line_height: Pixels,
    last_cursor: GridCellPoint,
    on_state_change: Option<Box<dyn Fn(&str, &mut App) + 'static>>,
    search: Option<TerminalSearch>,
    scrollbar: scrollbar::TerminalScrollbar,
    hovered_link: bool,
    capture: Option<CommandCapture>,
    // A PTY can switch users without reporting a new account. Invalidate
    // temporary AI authorizations whenever another source sends input.
    pub(crate) terminal_input_generation: u64,
    command_run: Option<command_run::CommandRun>,
    switch_feedback: Option<command_run::SwitchFeedback>,
    pub(crate) pending_directory: Option<String>,
    command_history: history::Recorder,
    pub(crate) shell_os: String,
    /// Shell family used for command alias injection: posix | powershell | cmd.
    pub(crate) shell: String,
    alias_shells: aliases::Shells,
    alias_inject: Option<aliases::AliasInject>,
    alias_feedback: Option<aliases::AliasFeedback>,
    pending_alias_sync: bool,
}

impl Focusable for TerminalView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

// Saved layouts use the original generated titles. Only local defaults should
// follow the UI language. In particular, an SSH alias may be "Local Terminal".
pub(crate) fn terminal_title(title: &str, local: bool) -> String {
    if local && !crate::i18n::english() {
        if title == "Local Terminal" {
            return "本地终端".into();
        }
        if let Some(number) = title.strip_prefix("Local #")
            && !number.is_empty()
            && number.bytes().all(|c| c.is_ascii_digit())
        {
            return format!("本地终端 #{number}");
        }
    }
    title.to_owned()
}

pub(crate) fn session_ended(reason: &str, reconnect: bool) -> String {
    use crate::i18n::tr;
    use kun_terminal::exit;

    let mut message = match reason {
        exit::IDLE_LOGOUT => {
            tr("远端 Shell 等待输入超时，已自动注销（SSH 心跳不算输入）").to_owned()
        }
        exit::NETWORK_LOST => tr("SSH 网络连接中断").to_owned(),
        exit::KEEPALIVE_TIMEOUT => tr("SSH 心跳超时，服务器未响应").to_owned(),
        exit::REMOTE_CLOSED => tr("服务器已关闭 SSH 会话，未提供退出状态").to_owned(),
        "exited (0)" => format!("{} · {} 0", tr("会话正常退出"), tr("退出码")),
        "closed" | "disconnected" if reconnect => tr("SSH 会话已断开，原因未知").to_owned(),
        "closed" => tr("会话已关闭").to_owned(),
        "disconnected" => tr("会话已断开").to_owned(),
        _ => {
            if let Some(code) = reason
                .strip_prefix("exited (")
                .and_then(|s| s.strip_suffix(')'))
                .and_then(|s| s.parse::<u32>().ok())
            {
                format!("{} · {} {code}", tr("会话已退出"), tr("退出码"))
            } else if let Some(signal) = reason.strip_prefix(exit::SIGNAL_PREFIX) {
                format!("{} {signal}", tr("会话被信号终止"))
            } else {
                crate::i18n::error(reason)
            }
        }
    };
    if reconnect {
        message.push_str(" · ");
        message.push_str(tr("按 Enter 重连"));
    }
    message
}

impl TerminalView {
    pub(crate) fn display_title(&self) -> String {
        terminal_title(&self.title, self.connection_id.is_none())
    }

    pub fn new(
        session_id: String,
        pane_id: String,
        title: impl Into<SharedString>,
        connection_id: Option<String>,
        transport: Arc<dyn TerminalTransport>,
        theme_skin: impl Into<ThemeSkin>,
        font_size: f32,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        let prefs = cx
            .try_global::<TerminalPreferences>()
            .cloned()
            .unwrap_or_default();
        let mut engine = AlacrittyEngine::new(100, 30);
        engine.configure(
            prefs.scrollback_lines as usize,
            prefs.cursor_shape(),
            prefs.cursor_blink,
        );
        cx.observe_global::<TerminalPreferences>(|view, cx| {
            let next = cx.global::<TerminalPreferences>().clone();
            view.apply_preferences(next, cx);
        })
        .detach();
        cx.observe_global::<crate::persistence::AutoApplyAliases>(|view, cx| {
            if !crate::persistence::auto_apply_aliases(cx) {
                view.stop_automatic_aliases(cx);
            }
        })
        .detach();
        // Keystrokes immediately after opening a local tab can precede the
        // first frame. Never queue input across SSH handshakes or reconnects.
        let pending_local_input = (session_id.is_empty() && connection_id.is_none()).then(Vec::new);
        let preferred_font_family = prefs.font_family.clone();

        Self {
            session_id,
            pane_id,
            connection_id,
            title: title.into(),
            status: TerminalSessionStatus::Connecting,
            exit_reason: None,
            focus_handle,
            engine,
            output: output::TerminalOutput::default(),
            on_first_layout: None,
            pending_local_input,
            transport,
            close_on_drop: None,
            theme_skin: theme_skin.into(),
            font_size: font_size.clamp(10.0, 32.0),
            font_family: None,
            preferred_font_family,
            prefs,
            cursor_blink_visible: true,
            cursor_blink_task: None,
            bell_flash: None,
            last_bell_sound: None,
            selection: None,
            selection_offer: None,
            drag_anchor: None,
            ime_marked_text: String::new(),
            last_bounds: None,
            cell_width: px(8.4),
            line_height: px(18.0),
            last_cursor: GridCellPoint { col: 0, row: 0 },
            on_state_change: None,
            search: None,
            scrollbar: scrollbar::TerminalScrollbar::default(),
            hovered_link: false,
            capture: None,
            terminal_input_generation: 0,
            command_run: None,
            switch_feedback: None,
            pending_directory: None,
            command_history: history::Recorder::default(),
            shell_os: String::new(),
            shell: String::new(),
            alias_shells: aliases::Shells::default(),
            alias_inject: None,
            alias_feedback: None,
            pending_alias_sync: false,
        }
    }

    pub(crate) fn on_first_layout(
        &mut self,
        callback: impl FnOnce(u16, u16, &mut Window, &mut App) + 'static,
    ) {
        self.on_first_layout = Some(Box::new(callback));
    }

    pub(crate) fn grid_size(&self) -> Option<(u16, u16)> {
        self.output.viewport
    }

    pub fn set_close_on_drop(&mut self, backend: Arc<dyn kun_core::SessionBackend>) {
        self.close_on_drop = Some(backend);
    }

    pub fn attach_session(
        &mut self,
        session_id: String,
        shell_os: String,
        shell: String,
        transport: Arc<dyn TerminalTransport>,
        rx: Receiver<PtyEvent>,
        cx: &mut Context<Self>,
    ) {
        let first_connection = self.session_id.is_empty();
        self.command_history = history::Recorder::default();
        self.command_run = None;
        self.switch_feedback = None;
        self.clear_alias_inject();
        if !first_connection
            && self.session_id != session_id
            && let Some(backend) = &self.close_on_drop
        {
            let _ = backend.close_session(&self.session_id);
        }
        self.session_id = session_id;
        self.shell_os = shell_os;
        self.shell = shell;
        self.transport = transport;
        if self.pending_local_input.is_none() {
            self.ime_marked_text.clear();
        }
        self.drag_anchor = None;
        self.selection = None;
        self.selection_offer = None;
        self.engine.reset_scroll();
        self.scrollbar = scrollbar::TerminalScrollbar::default();
        if let Some((cols, rows)) = self.output.viewport {
            let _ = self.transport.resize(cols, rows);
        }
        if first_connection {
            self.engine.feed(b"\x1b[2J\x1b[H");
            cx.notify();
        } else {
            self.engine.feed(b"\x1b[?1049l\x1b[0m\r\n");
            self.notice(crate::i18n::tr("SSH 已重新连接"), cx);
        }
        self.start_output(rx, false, cx);
        if let Some(bytes) = self.pending_local_input.take() {
            self.write_bytes(&bytes, cx);
        }
    }

    pub(crate) fn local_start_failed(&mut self, message: &str, cx: &mut Context<Self>) {
        self.pending_local_input = None;
        self.status = TerminalSessionStatus::Closed;
        self.notice(message, cx);
    }

    pub fn set_on_state_change(&mut self, cb: impl Fn(&str, &mut App) + 'static) {
        self.on_state_change = Some(Box::new(cb));
    }

    pub fn set_theme_skin(&mut self, skin: ThemeSkin, cx: &mut Context<Self>) {
        if self.theme_skin != skin {
            self.theme_skin = skin;
            cx.notify();
        }
    }

    pub fn set_font_size(&mut self, font_size: f32, cx: &mut Context<Self>) {
        let clamped = font_size.clamp(10.0, 32.0);
        if (self.font_size - clamped).abs() > 0.1 {
            self.font_size = clamped;
            cx.notify();
        }
    }

    pub fn set_font_family(&mut self, family: &str, cx: &mut Context<Self>) {
        if self.preferred_font_family != family {
            self.preferred_font_family = family.to_owned();
            self.font_family = None;
            cx.notify();
        }
    }

    pub(crate) fn apply_preferences(&mut self, next: TerminalPreferences, cx: &mut Context<Self>) {
        self.font_size = (next.font_size as f32).clamp(10.0, 32.0);
        if self.preferred_font_family != next.font_family {
            self.preferred_font_family = next.font_family.clone();
            self.font_family = None;
        }
        self.engine.configure(
            next.scrollback_lines as usize,
            next.cursor_shape(),
            next.cursor_blink,
        );
        if !next.selection_ask_ai {
            self.selection_offer = None;
        }
        self.prefs = next;
        self.sync_cursor_blink(cx);
        cx.notify();
    }

    pub(super) fn sync_cursor_blink(&mut self, cx: &mut Context<Self>) {
        self.cursor_blink_visible = true;
        if !self.prefs.cursor_blink || self.status != TerminalSessionStatus::Active {
            self.cursor_blink_task = None;
            return;
        }
        self.cursor_blink_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(530))
                    .await;
                let keep_going = this
                    .update(cx, |view, cx| {
                        if !view.prefs.cursor_blink || view.status != TerminalSessionStatus::Active
                        {
                            view.cursor_blink_visible = true;
                            view.cursor_blink_task = None;
                            return false;
                        }
                        view.cursor_blink_visible = !view.cursor_blink_visible;
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        }));
    }

    fn reset_cursor_blink(&mut self, cx: &mut Context<Self>) {
        if self.prefs.cursor_blink && self.status == TerminalSessionStatus::Active {
            self.sync_cursor_blink(cx);
        }
    }

    pub(super) fn trigger_bell(&mut self, cx: &mut Context<Self>) {
        match self.prefs.bell {
            TerminalBellMode::None => {}
            TerminalBellMode::Visual => self.flash_bell(cx),
            TerminalBellMode::Sound => {
                let now = Instant::now();
                let allowed = self
                    .last_bell_sound
                    .is_none_or(|last| now.duration_since(last) >= Duration::from_millis(250));
                if allowed {
                    self.last_bell_sound = Some(now);
                    if !play_system_bell_sound() {
                        self.flash_bell(cx);
                    }
                }
            }
        }
    }

    fn flash_bell(&mut self, cx: &mut Context<Self>) {
        self.bell_flash = Some(crate::feedback::Timed::with_duration(
            (),
            Duration::from_millis(180),
            cx,
            |view| view.bell_flash = None,
        ));
    }

    #[allow(dead_code)]
    pub fn font_size(&self) -> f32 {
        self.font_size
    }

    pub fn write_bytes(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        if !bytes.is_empty() {
            self.terminal_input_generation = self.terminal_input_generation.wrapping_add(1);
        }
        self.write_terminal_input(bytes, cx);
    }

    fn write_terminal_input(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        self.dismiss_selection_offer(cx);
        if let Some(pending) = &mut self.pending_local_input {
            pending.extend_from_slice(bytes);
            return;
        }
        if bytes.is_empty() || self.status != TerminalSessionStatus::Active {
            return;
        }
        // Manual input always takes control, including paste and Ctrl+C.
        self.alias_switch_input(bytes, cx);
        self.cancel_pending_alias_inject(cx);
        if self.cancel_command_with_feedback(cx) && bytes == b"\x03" {
            cx.notify();
            return;
        }
        if bytes == b"\x03"
            && let Some(mut capture) = self.capture.take()
        {
            let pending = capture.take_pending_display();
            if !pending.is_empty() {
                self.output.feed(&mut self.engine, &pending);
            }
            capture.fail(crate::i18n::tr("已取消命令。"));
        }
        self.track_history_input(bytes, cx);
        self.reset_cursor_blink(cx);
        self.engine.reset_scroll();
        self.drag_anchor = None;
        self.selection = None;
        let _ = self.transport.write(bytes);
        cx.notify();
    }

    pub fn clear_buffer(&mut self, cx: &mut Context<Self>) {
        self.selection_offer = None;
        self.cancel_command_with_feedback(cx);
        self.engine.clear_history();
        self.scrollbar = scrollbar::TerminalScrollbar::default();
        self.drag_anchor = None;
        self.selection = None;
        // Send Ctrl+L so active shell redraws prompt cleanly.
        let _ = self.transport.write(b"\x0c");
        cx.notify();
    }

    fn selected_text(&self) -> Option<String> {
        let sel = self.selection?;
        let text = self.engine.text_in_selection(
            (sel.anchor.col, sel.anchor.row),
            (sel.head.col, sel.head.row),
        );
        (!text.trim().is_empty()).then_some(text)
    }

    pub fn copy_selection(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(text) = self.selected_text() else {
            return false;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        true
    }

    pub(crate) fn select_all(&mut self, cx: &mut Context<Self>) {
        let (cols, rows) = (self.engine.cols(), self.engine.rows());
        if cols == 0 || rows == 0 {
            return;
        }
        self.selection = Some(TerminalSelection {
            anchor: GridCellPoint { col: 0, row: 0 },
            head: GridCellPoint {
                col: cols - 1,
                row: rows - 1,
            },
        });
        self.selection_offer = None;
        cx.notify();
    }

    pub fn paste_clipboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_selection_offer(cx);
        if !self.accepts_input() {
            return;
        }
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            return;
        };
        if self.prefs.confirm_multiline_paste && (text.contains('\n') || text.contains('\r')) {
            let line_count = text.lines().count().max(2);
            let mut preview = String::new();
            for (idx, line) in text.lines().take(3).enumerate() {
                if idx > 0 {
                    preview.push('\n');
                }
                for ch in line.chars().take(60) {
                    if preview.chars().count() >= 180 {
                        break;
                    }
                    preview.push(ch);
                }
            }
            if text.lines().count() > 3 || text.chars().count() > 180 {
                preview.push_str("\n…");
            }
            let detail = if crate::i18n::english() {
                format!("About to paste {line_count} lines into the terminal:\n\n{preview}")
            } else {
                format!("即将向终端粘贴 {line_count} 行内容：\n\n{preview}")
            };
            let answer = window.prompt(
                PromptLevel::Warning,
                crate::i18n::tr("确认粘贴多行内容？"),
                Some(&detail),
                &[crate::i18n::tr("取消"), crate::i18n::tr("粘贴")],
                cx,
            );
            cx.spawn_in(window, async move |this, cx| {
                if answer.await.ok() == Some(1) {
                    let _ = this.update_in(cx, |view, window, cx| {
                        view.send_pasted_text(&text, cx);
                        window.focus(&view.focus_handle, cx);
                    });
                }
            })
            .detach();
            return;
        }
        self.send_pasted_text(&text, cx);
    }

    pub(crate) fn run_command_snippet(&mut self, text: &str, cx: &mut Context<Self>) {
        if self.command_run.is_some() {
            return;
        }
        let text = text.trim_end_matches(['\r', '\n']);
        if !text.is_empty() {
            self.send_pasted_text(text, cx);
            self.write_bytes(b"\r", cx);
        }
    }

    fn send_pasted_text(&mut self, text: &str, cx: &mut Context<Self>) {
        if text.is_empty() || !self.accepts_input() {
            return;
        }
        let normalized = text.replace("\r\n", "\r").replace('\n', "\r");
        if self.engine.bracketed_paste() {
            let mut buf = Vec::with_capacity(normalized.len() + 12);
            buf.extend_from_slice(b"\x1b[200~");
            buf.extend_from_slice(normalized.as_bytes());
            buf.extend_from_slice(b"\x1b[201~");
            self.write_bytes(&buf, cx);
        } else {
            self.write_bytes(normalized.as_bytes(), cx);
        }
    }

    fn accepts_input(&self) -> bool {
        self.status == TerminalSessionStatus::Active || self.pending_local_input.is_some()
    }

    fn mark_closed(&mut self, reason: &str, cx: &mut Context<Self>) {
        self.selection_offer = None;
        self.pending_directory = None;
        self.close_history_block(cx);
        self.take_command_run();
        self.switch_feedback = None;
        self.clear_alias_inject();
        if let Some(mut capture) = self.capture.take() {
            let pending = capture.take_pending_display();
            if !pending.is_empty() {
                self.output.feed(&mut self.engine, &pending);
            }
            capture.fail(crate::i18n::tr("终端连接已关闭。"));
        }
        self.status = TerminalSessionStatus::Closed;
        self.cursor_blink_task = None;
        self.cursor_blink_visible = true;
        let message = session_ended(reason, self.connection_id.is_some());
        self.exit_reason = Some(reason.replace(char::is_control, " "));
        self.notice(&message, cx);
        if let Some(cb) = &self.on_state_change {
            cb(&self.session_id, cx);
        }
    }

    pub fn notice(&mut self, message: &str, cx: &mut Context<Self>) {
        let message = message.replace(char::is_control, " ");
        self.output.feed(
            &mut self.engine,
            format!("\r\n\x1b[90m[{message}]\x1b[0m\r\n").as_bytes(),
        );
        cx.notify();
    }

    fn effective_terminal_skin(&self) -> ThemeSkin {
        ThemeSkin::from_id(&self.prefs.theme).unwrap_or(self.theme_skin)
    }

    fn palette(&self) -> TerminalPalette {
        KunTheme::for_skin(self.effective_terminal_skin()).terminal
    }

    fn resolve_mono_font_family(&mut self, window: &Window) -> SharedString {
        if let Some(cached) = &self.font_family {
            return cached.clone();
        }
        let available = window.text_system().all_font_names();
        let chosen = crate::terminal_fonts::resolve(&self.preferred_font_family, &available);
        let family: SharedString = chosen.into();
        self.font_family = Some(family.clone());
        family
    }

    fn point_to_cell(&self, pos: Point<Pixels>) -> Option<GridCellPoint> {
        let bounds = self.last_bounds?;
        let cw = self.cell_width.max(px(1.0));
        let lh = self.line_height.max(px(1.0));
        let rel_x = (pos.x - bounds.left()).max(px(0.0));
        let rel_y = (pos.y - bounds.top()).max(px(0.0));
        let col = ((rel_x / cw).floor() as usize).min(self.engine.cols().saturating_sub(1));
        let row = ((rel_y / lh).floor() as usize).min(self.engine.rows().saturating_sub(1));
        Some(GridCellPoint { col, row })
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus_handle, cx);
        window.prevent_default();
        self.dismiss_selection_offer(cx);
        self.drag_anchor = None;

        // Selection already copied on release. Never overwrite a newer clipboard
        // value with the cells currently underneath an old highlight.
        if event.button == MouseButton::Right {
            match self.prefs.right_click_action {
                TerminalRightClickAction::Paste => self.paste_clipboard(window, cx),
                TerminalRightClickAction::Menu | TerminalRightClickAction::None => {}
            }
            return;
        }

        let Some(cell) = self.point_to_cell(event.position) else {
            return;
        };
        if (event.modifiers.platform || event.modifiers.control)
            && let Some(link) = self.engine.link_at(cell.col, cell.row)
        {
            cx.open_url(&link);
            cx.stop_propagation();
            return;
        }
        if (event.modifiers.platform || event.modifiers.control)
            && self.connection_id.is_some()
            && let Some(link) = self.engine.file_link_at(cell.col, cell.row)
        {
            cx.emit(OpenTerminalPath {
                session_id: self.session_id.clone(),
                path: link.path,
                line: link.line,
                column: link.column,
            });
            cx.stop_propagation();
            return;
        }

        if event.click_count == 2 {
            self.selection =
                self.engine
                    .word_at(cell.col, cell.row)
                    .map(|(start, end)| TerminalSelection {
                        anchor: GridCellPoint { col: start, ..cell },
                        head: GridCellPoint { col: end, ..cell },
                    });
            if self.prefs.copy_on_select {
                self.copy_selection(cx);
            }
        } else {
            self.selection = None;
            self.drag_anchor = Some(cell);
        }
        cx.notify();
    }

    fn drag_selection(&self, pos: Point<Pixels>) -> Option<TerminalSelection> {
        let anchor = self.drag_anchor?;
        let head = self.point_to_cell(pos)?;
        (anchor != head).then_some(TerminalSelection { anchor, head })
    }

    fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.scrollbar.grab.is_some() {
            if event.pressed_button == Some(MouseButton::Left) {
                self.scroll_from_pointer(event.position.y, cx);
            } else {
                self.scrollbar.grab = None;
                cx.notify();
            }
            return;
        }
        let hovered_link = self.drag_anchor.is_none()
            && self
                .last_bounds
                .is_some_and(|bounds| bounds.contains(&event.position))
            && self.point_to_cell(event.position).is_some_and(|cell| {
                self.engine.link_at(cell.col, cell.row).is_some()
                    || (self.connection_id.is_some()
                        && self.engine.file_link_at(cell.col, cell.row).is_some())
            });
        if self.hovered_link != hovered_link {
            self.hovered_link = hovered_link;
            cx.notify();
        }
        if self.drag_anchor.is_none() {
            return;
        }
        if event.pressed_button != Some(MouseButton::Left) {
            // The window can lose the button-up event while focus changes.
            self.drag_anchor = None;
            self.selection = None;
            cx.notify();
            return;
        }
        let selection = self.drag_selection(event.position);
        if self.selection != selection {
            self.selection = selection;
            cx.notify();
        }
    }

    fn on_mouse_up(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.scrollbar.grab.is_some() {
            self.scroll_from_pointer(event.position.y, cx);
            self.scrollbar.grab = None;
            self.reveal_scrollbar(cx);
            cx.notify();
            return;
        }
        if self.drag_anchor.is_some() {
            // Use the release point even if the last move was coalesced or
            // was outside the pane. Only commit a non-empty drag once.
            self.selection = self.drag_selection(event.position);
            self.drag_anchor = None;
            if let Some(sel) = self.selection
                && let Some(text) = self.selected_text()
            {
                if self.prefs.selection_ask_ai {
                    self.offer_selection(sel, &text);
                }
                if self.prefs.copy_on_select {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
            }
            cx.notify();
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let ks = &event.keystroke;
        let mods = ks.modifiers;
        let key = ks.key.as_str();

        // Allow app-level window shortcuts handled outside terminal encoding to bubble up.
        if mods.platform && matches!(key, "q" | "[" | "]") {
            return;
        }

        // Copy / Paste / Clear / Zoom shortcuts.
        if (mods.platform && !mods.control && !mods.alt)
            || (!cfg!(target_os = "macos") && mods.control && mods.shift)
        {
            match key {
                "c" => {
                    if self.copy_selection(cx) {
                        cx.stop_propagation();
                        return;
                    }
                    if mods.platform {
                        cx.stop_propagation();
                        return;
                    }
                }
                "v" => {
                    self.paste_clipboard(window, cx);
                    cx.stop_propagation();
                    return;
                }
                _ => {}
            }
        }

        // While IME preedit composition is active, let EntityInputHandler manage keystrokes.
        if !self.accepts_input() || !self.ime_marked_text.is_empty() {
            return;
        }

        let palette = self.palette();
        let snap = self.engine.snapshot(&palette);
        let app_cursor = snap.mode_app_cursor;

        if let Some(seq) =
            encode_special_or_control_key(key, mods, app_cursor, self.prefs.option_as_meta)
        {
            self.write_bytes(&seq, cx);
            cx.stop_propagation();
        }
        // IMPORTANT: Ordinary printable keys are NOT handled here — GPUI routes them
        // through EntityInputHandler::replace_text_in_range / replace_and_mark_text_in_range
        // so native dead keys & Chinese IME work without duplicate characters.
    }
}

fn xterm_modifier_param(mods: gpui_kit::Modifiers) -> Option<u8> {
    let mut code = 1u8;
    if mods.shift {
        code += 1;
    }
    if mods.alt {
        code += 2;
    }
    if mods.control {
        code += 4;
    }
    (code > 1).then_some(code)
}

fn encode_special_or_control_key(
    key: &str,
    mods: gpui_kit::Modifiers,
    app_cursor: bool,
    option_as_meta: bool,
) -> Option<Vec<u8>> {
    if mods.platform {
        return None;
    }

    // Control + ASCII key combinations.
    if mods.control && !mods.alt {
        if key.len() == 1 {
            let b = key.as_bytes()[0].to_ascii_lowercase();
            if b.is_ascii_lowercase() {
                return Some(vec![b - b'a' + 1]);
            }
            return match b {
                b'[' => Some(vec![0x1b]),
                b'\\' => Some(vec![0x1c]),
                b']' => Some(vec![0x1d]),
                b'^' | b'6' => Some(vec![0x1e]),
                b'_' | b'-' => Some(vec![0x1f]),
                b'@' | b'2' => Some(vec![0x00]),
                _ => None,
            };
        }
        if key == "space" {
            return Some(vec![0x00]);
        }
    }

    // Alt/Option + ASCII single key sends ESC-prefixed Meta sequence.
    if option_as_meta && mods.alt && !mods.control && key.len() == 1 {
        let b = key.as_bytes()[0];
        if b.is_ascii() {
            let out_byte = if mods.shift {
                b.to_ascii_uppercase()
            } else {
                b
            };
            return Some(vec![0x1b, out_byte]);
        }
    }

    let mod_param = xterm_modifier_param(mods);

    let arrow = |suffix: char| -> Vec<u8> {
        if let Some(m) = mod_param {
            format!("\x1b[1;{m}{suffix}").into_bytes()
        } else if app_cursor {
            format!("\x1bO{suffix}").into_bytes()
        } else {
            format!("\x1b[{suffix}").into_bytes()
        }
    };

    let tilde_key = |code: u8| -> Vec<u8> {
        if let Some(m) = mod_param {
            format!("\x1b[{code};{m}~").into_bytes()
        } else {
            format!("\x1b[{code}~").into_bytes()
        }
    };

    let f_key_ss3 = |suffix: char, code: u8| -> Vec<u8> {
        if let Some(m) = mod_param {
            format!("\x1b[1;{m}{suffix}").into_bytes()
        } else {
            let _ = code;
            format!("\x1bO{suffix}").into_bytes()
        }
    };

    match key {
        "enter" => Some(b"\r".to_vec()),
        "backspace" => {
            if option_as_meta && mods.alt {
                Some(b"\x1b\x7f".to_vec())
            } else {
                Some(b"\x7f".to_vec())
            }
        }
        "tab" => {
            if mods.shift {
                Some(b"\x1b[Z".to_vec())
            } else {
                Some(b"\t".to_vec())
            }
        }
        "escape" => Some(b"\x1b".to_vec()),
        "up" => Some(arrow('A')),
        "down" => Some(arrow('B')),
        "right" => Some(arrow('C')),
        "left" => Some(arrow('D')),
        "home" => Some(arrow('H')),
        "end" => Some(arrow('F')),
        "insert" => Some(tilde_key(2)),
        "delete" => Some(tilde_key(3)),
        "pageup" => Some(tilde_key(5)),
        "pagedown" => Some(tilde_key(6)),
        "f1" => Some(f_key_ss3('P', 11)),
        "f2" => Some(f_key_ss3('Q', 12)),
        "f3" => Some(f_key_ss3('R', 13)),
        "f4" => Some(f_key_ss3('S', 14)),
        "f5" => Some(tilde_key(15)),
        "f6" => Some(tilde_key(17)),
        "f7" => Some(tilde_key(18)),
        "f8" => Some(tilde_key(19)),
        "f9" => Some(tilde_key(20)),
        "f10" => Some(tilde_key(21)),
        "f11" => Some(tilde_key(23)),
        "f12" => Some(tilde_key(24)),
        _ => None,
    }
}

impl EntityInputHandler for TerminalView {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let len_utf16 = self.ime_marked_text.encode_utf16().count();
        let start = range_utf16.start.min(len_utf16);
        let end = range_utf16.end.min(len_utf16).max(start);
        *adjusted_range = Some(start..end);
        let utf16_slice: Vec<u16> = self
            .ime_marked_text
            .encode_utf16()
            .skip(start)
            .take(end - start)
            .collect();
        String::from_utf16(&utf16_slice).ok()
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let len_utf16 = self.ime_marked_text.encode_utf16().count();
        Some(UTF16Selection {
            range: len_utf16..len_utf16,
            reversed: false,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        if self.ime_marked_text.is_empty() {
            None
        } else {
            Some(0..self.ime_marked_text.encode_utf16().count())
        }
    }

    fn unmark_text(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if !self.ime_marked_text.is_empty() {
            self.ime_marked_text.clear();
            self.alias_ime_changed(cx);
            cx.notify();
        }
    }

    fn replace_text_in_range(
        &mut self,
        _range_utf16: Option<Range<usize>>,
        new_text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let had_marked = !self.ime_marked_text.is_empty();
        self.ime_marked_text.clear();
        if !new_text.is_empty() {
            if new_text.contains('\n') || new_text.contains('\r') {
                self.send_pasted_text(new_text, cx);
            } else {
                self.write_bytes(new_text.as_bytes(), cx);
            }
        } else {
            if had_marked {
                self.alias_ime_changed(cx);
            }
            cx.notify();
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _range_utf16: Option<Range<usize>>,
        new_text: &str,
        _new_selected_range: Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.cancel_command_with_feedback(cx);
        self.selection_offer = None;
        self.ime_marked_text = new_text.to_string();
        self.alias_ime_changed(cx);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let x = bounds.left() + self.cell_width * (self.last_cursor.col as f32);
        let y = bounds.top() + self.line_height * (self.last_cursor.row as f32);
        Some(Bounds::new(
            point(x, y),
            size(self.cell_width, self.line_height),
        ))
    }

    fn character_index_for_point(
        &mut self,
        _point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.ime_marked_text.encode_utf16().count())
    }
}

struct PositionedText {
    origin: Point<Pixels>,
    line: ShapedLine,
}

struct TerminalPrepaintState {
    bg_quads: Vec<PaintQuad>,
    selection_quads: Vec<PaintQuad>,
    text_runs: Vec<PositionedText>,
    cursor_quad: Option<PaintQuad>,
    cursor_text: Option<PositionedText>,
    ime_quad: Option<PaintQuad>,
    ime_line: Option<PositionedText>,
    line_height: Pixels,
}

struct TerminalElement {
    view: Entity<TerminalView>,
}

impl Element for TerminalElement {
    type RequestLayoutState = ();
    type PrepaintState = TerminalPrepaintState;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui_kit::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = relative(1.0).into();
        style.size.height = relative(1.0).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui_kit::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let (
            palette,
            font_size,
            line_height_percent,
            font_family,
            selection,
            ime_marked,
            is_focused,
            cursor_blink_on,
        ) = self.view.update(cx, |view, cx| {
            let family = view.resolve_mono_font_family(window);
            let focus_handle = view.focus_handle.clone();
            (
                view.palette(),
                view.font_size,
                view.prefs.line_height_percent,
                family,
                view.selection.or_else(|| view.visible_search_match()),
                view.ime_marked_text.clone(),
                focus_handle.is_focused(window) && cx.is_self_focused_or_active(window),
                !view.prefs.cursor_blink || view.cursor_blink_visible,
            )
        });

        let base_font = Font {
            family: font_family,
            features: crate::terminal_fonts::grid_features(),
            ..gpui_kit::font("")
        };
        let font_px = px(font_size);
        let line_height =
            px((font_size * (line_height_percent.clamp(100, 200) as f32 / 100.0)).ceil());

        let measure_run = TextRun {
            len: 10,
            font: base_font.clone(),
            color: gpui_kit::white(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let measured =
            window
                .text_system()
                .shape_line("MMMMMMMMMM".into(), font_px, &[measure_run], None);
        let cell_width = (measured.width / 10.0).max(px(6.0));

        let cols = (bounds.size.width / cell_width).floor() as u16;
        let rows = (bounds.size.height / line_height).floor() as u16;

        let snap: TerminalSnapshot = self.view.update(cx, |view, cx| {
            view.last_bounds = Some(bounds);
            view.cell_width = cell_width;
            view.line_height = line_height;
            if view.output.measure(&mut view.engine, cols, rows) {
                if view.status == TerminalSessionStatus::Active {
                    let _ = view.transport.resize(cols, rows);
                }
                if let Some(start) = view.on_first_layout.take() {
                    window.defer(cx, move |window, cx| start(cols, rows, window, cx));
                }
            }
            let snap = view.engine.snapshot(&palette);
            view.last_cursor = GridCellPoint {
                col: snap.cursor.col,
                row: snap.cursor.row,
            };
            snap
        });

        // 1. Background quads (coalesced horizontally per row).
        let mut bg_quads = Vec::new();
        for row in 0..snap.rows {
            let y = bounds.top() + line_height * (row as f32);
            let mut col = 0;
            while col < snap.cols {
                let cell = &snap.cells[row * snap.cols + col];
                if cell.bg == palette.background {
                    col += 1;
                    continue;
                }
                let bg = cell.bg;
                let start = col;
                col += 1;
                while col < snap.cols && snap.cells[row * snap.cols + col].bg == bg {
                    col += 1;
                }
                let span = (col - start) as f32;
                bg_quads.push(fill(
                    Bounds::new(
                        point(bounds.left() + cell_width * (start as f32), y),
                        size(cell_width * span, line_height),
                    ),
                    hsla_from_terminal_rgb(bg),
                ));
            }
        }

        // 2. Selection highlight quads.
        let mut selection_quads = Vec::new();
        if let Some(sel) = selection {
            let (start, end) = sel.ordered();
            let sel_bg = hsla_from_terminal_rgb_alpha(palette.selection_bg, 0xd8);
            for row in start.row.min(snap.rows - 1)..=end.row.min(snap.rows - 1) {
                let c_start = if row == start.row {
                    start.col.min(snap.cols - 1)
                } else {
                    0
                };
                let c_end = if row == end.row {
                    end.col.min(snap.cols - 1)
                } else {
                    snap.cols - 1
                };
                if c_start <= c_end {
                    let y = bounds.top() + line_height * (row as f32);
                    let x = bounds.left() + cell_width * (c_start as f32);
                    let w = cell_width * ((c_end - c_start + 1) as f32);
                    selection_quads
                        .push(fill(Bounds::new(point(x, y), size(w, line_height)), sel_bg));
                }
            }
        }

        // 3. Text runs: coalesce styled ASCII segments, but position every non-ASCII/wide glyph
        // at exact `col * cell_width` so CJK/box-drawing columns never drift.
        let mut text_runs = Vec::with_capacity(snap.rows * 2);
        let mut ascii_buf = String::with_capacity(snap.cols);
        for row in 0..snap.rows {
            let y = bounds.top() + line_height * (row as f32);
            let mut col = 0;
            while col < snap.cols {
                let cell = &snap.cells[row * snap.cols + col];
                if cell.wide_spacer {
                    col += 1;
                    continue;
                }
                let is_styled_blank = cell.c == ' ' && !cell.underline && !cell.strikethrough;
                if is_styled_blank {
                    col += 1;
                    continue;
                }

                let is_fast_ascii = !cell.wide && cell.c.is_ascii() && !cell.c.is_control();
                if is_fast_ascii {
                    let start_col = col;
                    let style_key = (
                        cell.fg,
                        cell.bold,
                        cell.italic,
                        cell.underline,
                        cell.strikethrough,
                    );
                    ascii_buf.clear();
                    ascii_buf.push(cell.c);
                    col += 1;
                    while col < snap.cols {
                        let next = &snap.cells[row * snap.cols + col];
                        if next.wide_spacer
                            || next.wide
                            || !next.c.is_ascii()
                            || next.c.is_control()
                        {
                            break;
                        }
                        let next_key = (
                            next.fg,
                            next.bold,
                            next.italic,
                            next.underline,
                            next.strikethrough,
                        );
                        if next_key != style_key {
                            break;
                        }
                        ascii_buf.push(next.c);
                        col += 1;
                    }
                    // Trim trailing spaces if un-decorated so we shape less.
                    if !style_key.3 && !style_key.4 {
                        while ascii_buf.ends_with(' ') {
                            ascii_buf.pop();
                        }
                    }
                    if !ascii_buf.is_empty() {
                        let run = build_text_run(
                            ascii_buf.len(),
                            &base_font,
                            style_key.0,
                            style_key.1,
                            style_key.2,
                            style_key.3,
                            style_key.4,
                        );
                        let text: SharedString = ascii_buf.clone().into();
                        let shaped = window.text_system().shape_line(text, font_px, &[run], None);
                        text_runs.push(PositionedText {
                            origin: point(bounds.left() + cell_width * (start_col as f32), y),
                            line: shaped,
                        });
                    }
                } else {
                    let mut ch_buf = [0u8; 4];
                    let ch_str = cell.c.encode_utf8(&mut ch_buf);
                    let run = build_text_run(
                        ch_str.len(),
                        &base_font,
                        cell.fg,
                        cell.bold,
                        cell.italic,
                        cell.underline,
                        cell.strikethrough,
                    );
                    let shaped = window.text_system().shape_line(
                        ch_str.to_owned().into(),
                        font_px,
                        &[run],
                        None,
                    );
                    text_runs.push(PositionedText {
                        origin: point(bounds.left() + cell_width * (col as f32), y),
                        line: shaped,
                    });
                    col += if cell.wide { 2 } else { 1 };
                }
            }
        }

        // 4. Cursor rendering.
        let mut cursor_quad = None;
        let mut cursor_text = None;
        if snap.cursor.visible && snap.cursor.row < snap.rows && snap.cursor.col < snap.cols {
            let cx_pos = bounds.left() + cell_width * (snap.cursor.col as f32);
            let cy_pos = bounds.top() + line_height * (snap.cursor.row as f32);
            let cur_cell = &snap.cells[snap.cursor.row * snap.cols + snap.cursor.col];
            let span = if cur_cell.wide { 2.0 } else { 1.0 };
            let c_bounds = Bounds::new(point(cx_pos, cy_pos), size(cell_width * span, line_height));
            let cursor_hsla = hsla_from_terminal_rgb(palette.cursor);

            if !is_focused || snap.cursor.shape == TerminalCursorShape::HollowBlock {
                cursor_quad = Some(outline(c_bounds, cursor_hsla, BorderStyle::Solid));
            } else if cursor_blink_on {
                match snap.cursor.shape {
                    TerminalCursorShape::Block => {
                        cursor_quad = Some(fill(c_bounds, cursor_hsla));
                        if cur_cell.c != ' ' && !cur_cell.wide_spacer {
                            let mut buf = [0u8; 4];
                            let s = cur_cell.c.encode_utf8(&mut buf);
                            let run = build_text_run(
                                s.len(),
                                &base_font,
                                palette.background,
                                cur_cell.bold,
                                cur_cell.italic,
                                false,
                                false,
                            );
                            let line = window.text_system().shape_line(
                                s.to_owned().into(),
                                font_px,
                                &[run],
                                None,
                            );
                            cursor_text = Some(PositionedText {
                                origin: point(cx_pos, cy_pos),
                                line,
                            });
                        }
                    }
                    TerminalCursorShape::Underline => {
                        let bar = Bounds::new(
                            point(cx_pos, cy_pos + line_height - px(2.0)),
                            size(cell_width * span, px(2.0)),
                        );
                        cursor_quad = Some(fill(bar, cursor_hsla));
                    }
                    TerminalCursorShape::Beam => {
                        let bar = Bounds::new(point(cx_pos, cy_pos), size(px(2.0), line_height));
                        cursor_quad = Some(fill(bar, cursor_hsla));
                    }
                    TerminalCursorShape::HollowBlock | TerminalCursorShape::Hidden => {}
                }
            }
        }

        // 5. Inline IME preedit overlay at cursor position.
        let mut ime_quad = None;
        let mut ime_line = None;
        if !ime_marked.is_empty() {
            let cx_pos = bounds.left() + cell_width * (snap.cursor.col as f32);
            let cy_pos = bounds.top() + line_height * (snap.cursor.row as f32);
            let fg = hsla_from_terminal_rgb(palette.foreground);
            let bg = hsla_from_terminal_rgb(palette.selection_bg);
            let run = TextRun {
                len: ime_marked.len(),
                font: base_font,
                color: fg,
                background_color: None,
                underline: Some(UnderlineStyle {
                    color: Some(fg),
                    thickness: px(1.0),
                    wavy: false,
                }),
                strikethrough: None,
            };
            let shaped = window
                .text_system()
                .shape_line(ime_marked.into(), font_px, &[run], None);
            let preedit_w = shaped.width.max(cell_width);
            ime_quad = Some(fill(
                Bounds::new(point(cx_pos, cy_pos), size(preedit_w, line_height)),
                bg,
            ));
            ime_line = Some(PositionedText {
                origin: point(cx_pos, cy_pos),
                line: shaped,
            });
        }

        TerminalPrepaintState {
            bg_quads,
            selection_quads,
            text_runs,
            cursor_quad,
            cursor_text,
            ime_quad,
            ime_line,
            line_height,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui_kit::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus_handle = self.view.read(cx).focus_handle.clone();
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(bounds, self.view.clone()),
            cx,
        );

        for quad in prepaint.bg_quads.drain(..) {
            window.paint_quad(quad);
        }
        for quad in prepaint.selection_quads.drain(..) {
            window.paint_quad(quad);
        }
        for item in prepaint.text_runs.drain(..) {
            let _ = item.line.paint(
                item.origin,
                prepaint.line_height,
                TextAlign::Left,
                None,
                window,
                cx,
            );
        }
        if let Some(quad) = prepaint.cursor_quad.take() {
            window.paint_quad(quad);
        }
        if let Some(item) = prepaint.cursor_text.take() {
            let _ = item.line.paint(
                item.origin,
                prepaint.line_height,
                TextAlign::Left,
                None,
                window,
                cx,
            );
        }
        if let Some(quad) = prepaint.ime_quad.take() {
            window.paint_quad(quad);
        }
        if let Some(item) = prepaint.ime_line.take() {
            let _ = item.line.paint(
                item.origin,
                prepaint.line_height,
                TextAlign::Left,
                None,
                window,
                cx,
            );
        }
    }
}

fn build_text_run(
    len: usize,
    base_font: &Font,
    fg: kun_terminal::TerminalRgb,
    bold: bool,
    italic: bool,
    underline: bool,
    strikethrough: bool,
) -> TextRun {
    let mut font = base_font.clone();
    if bold {
        font.weight = FontWeight::BOLD;
    }
    if italic {
        font.style = FontStyle::Italic;
    }
    let color: Hsla = hsla_from_terminal_rgb(fg);
    TextRun {
        len,
        font,
        color,
        background_color: None,
        underline: underline.then_some(UnderlineStyle {
            color: Some(color),
            thickness: px(1.0),
            wavy: false,
        }),
        strikethrough: strikethrough.then_some(StrikethroughStyle {
            color: Some(color),
            thickness: px(1.0),
        }),
    }
}

/// Extension trait helper to check window activation safely without needing internal APIs.
trait AppWindowFocusCheck {
    fn is_self_focused_or_active(&self, window: &Window) -> bool;
}

impl AppWindowFocusCheck for App {
    fn is_self_focused_or_active(&self, window: &Window) -> bool {
        window.is_window_active()
    }
}

impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = KunTheme::for_skin(self.theme_skin);
        let term_theme = KunTheme::for_skin(self.effective_terminal_skin());
        let term_bg = hsla_from_terminal_rgb(term_theme.terminal.background);
        let bell_flash_bg = self
            .bell_flash
            .as_ref()
            .map(|_| hsla_from_terminal_rgb(term_theme.terminal.foreground).opacity(0.14));
        let menu_mode = self.prefs.right_click_action == TerminalRightClickAction::Menu;

        let root = div()
            .size_full()
            .bg(term_bg)
            .pl(px(8.0))
            .py(px(6.0))
            .relative()
            .flex()
            .key_context(TERMINAL_KEY_CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(
                cx.listener(|view, _: &crate::app::AskWithSelection, _, cx| {
                    if !view.ask_ai_selection(cx) {
                        cx.propagate();
                    }
                }),
            )
            .cursor(if self.hovered_link {
                CursorStyle::PointingHand
            } else {
                CursorStyle::IBeam
            })
            .capture_key_down(cx.listener(|view, event: &KeyDownEvent, window, cx| {
                if !event.keystroke.modifiers.platform && !event.keystroke.modifiers.control {
                    view.dismiss_selection_offer(cx);
                }
                if event.keystroke.key == "escape" && view.command_run.is_some() {
                    view.cancel_command_with_feedback(cx);
                    cx.notify();
                    cx.stop_propagation();
                } else if event.keystroke.key == "escape" && view.search.is_some() {
                    view.close_search(window, cx);
                    cx.stop_propagation();
                }
            }))
            .on_key_down(cx.listener(Self::on_key_down))
            .on_action(
                cx.listener(|view, _: &gpui_kit::component::input::Copy, _, cx| {
                    view.copy_selection(cx);
                }),
            )
            .on_action(
                cx.listener(|view, _: &gpui_kit::component::input::Paste, window, cx| {
                    view.paste_clipboard(window, cx);
                }),
            )
            // Include the padding around the grid. The search overlay and
            // scrollbar handle their own mouse events.
            .when(!menu_mode, |el| {
                el.on_mouse_down(MouseButton::Right, cx.listener(Self::on_mouse_down))
            })
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_scroll(cx.listener(Self::on_scroll_wheel))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .size_full()
                    .relative()
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
                    .child(TerminalElement { view: cx.entity() })
                    .children(self.render_selection_offer(&theme, cx)),
            )
            .child(self.render_scrollbar(&term_theme, window, cx))
            .children(self.render_command_status(&theme, cx))
            .children(self.render_alias_feedback(&theme))
            .children(self.render_directory_action(&theme, cx))
            .children(self.render_search(&theme, cx))
            .when_some(bell_flash_bg, |el, color| {
                el.child(div().absolute().inset_0().bg(color))
            })
            .when(self.hovered_link, |el| {
                el.child(
                    div()
                        .absolute()
                        .bottom(px(8.0))
                        .right(px(17.0))
                        .px(px(7.0))
                        .py(px(4.0))
                        .rounded(px(4.0))
                        .bg(theme.surface)
                        .border_1()
                        .border_color(theme.line)
                        .text_xs()
                        .text_color(theme.secondary_text())
                        .child(crate::i18n::tr(if cfg!(target_os = "macos") {
                            "⌘ + 单击打开链接"
                        } else {
                            "Ctrl + 单击打开链接"
                        })),
                )
            });

        if menu_mode {
            let entity = cx.entity().downgrade();
            root.context_menu(move |menu, window, cx| {
                let (has_selection, can_paste, can_ask_ai) = entity
                    .update(cx, |view, cx| {
                        window.focus(&view.focus_handle, cx);
                        view.dismiss_selection_offer(cx);
                        let selected = view.selected_text().is_some();
                        let pasteable = view.accepts_input()
                            && cx
                                .read_from_clipboard()
                                .and_then(|item| item.text())
                                .is_some_and(|text| !text.is_empty());
                        let ask = selected && !view.session_id.is_empty();
                        (selected, pasteable, ask)
                    })
                    .unwrap_or((false, false, false));

                let copy_target = entity.clone();
                let paste_target = entity.clone();
                let ask_target = entity.clone();
                let search_target = entity.clone();
                let clear_target = entity.clone();
                let mut menu = menu
                    .min_w(px(160.))
                    .item(
                        PopupMenuItem::new(crate::i18n::tr("复制"))
                            .icon(Icon::new(IconName::Copy))
                            .disabled(!has_selection)
                            .on_click(move |_, _, cx| {
                                let _ = copy_target.update(cx, |view, cx| {
                                    view.copy_selection(cx);
                                });
                            }),
                    )
                    .item(
                        PopupMenuItem::new(crate::i18n::tr("粘贴"))
                            .icon(Icon::new(IconName::ClipboardPaste))
                            .disabled(!can_paste)
                            .on_click(move |_, window, cx| {
                                let _ = paste_target.update(cx, |view, cx| {
                                    view.paste_clipboard(window, cx);
                                });
                            }),
                    );
                if can_ask_ai {
                    menu = menu.item(
                        PopupMenuItem::new(crate::i18n::tr("AI助手"))
                            .icon(Icon::new(IconName::Sparkles))
                            .on_click(move |_, _, cx| {
                                let _ = ask_target.update(cx, |view, cx| {
                                    view.ask_ai_selection(cx);
                                });
                            }),
                    );
                }
                let select_target = entity.clone();
                menu.item(
                    PopupMenuItem::new(crate::i18n::tr("全选"))
                        .icon(Icon::new(IconName::Check))
                        .on_click(move |_, _, cx| {
                            let _ = select_target.update(cx, |view, cx| {
                                view.select_all(cx);
                            });
                        }),
                )
                .separator()
                .item(
                    PopupMenuItem::new(crate::i18n::tr("搜索缓冲区"))
                        .icon(Icon::new(IconName::Search))
                        .on_click(move |_, window, cx| {
                            let _ = search_target.update(cx, |view, cx| {
                                view.open_search(window, cx);
                            });
                        }),
                )
                .item(
                    PopupMenuItem::new(crate::i18n::tr("清空终端"))
                        .icon(Icon::new(IconName::Eraser))
                        .on_click(move |_, _, cx| {
                            let _ = clear_target.update(cx, |view, cx| {
                                view.clear_buffer(cx);
                            });
                        }),
                )
            })
            .into_any_element()
        } else {
            root.into_any_element()
        }
    }
}

fn play_system_bell_sound() -> bool {
    #[cfg(test)]
    {
        true
    }
    #[cfg(all(not(test), target_os = "macos"))]
    {
        unsafe extern "C" {
            fn NSBeep();
        }
        unsafe {
            NSBeep();
        }
        true
    }
    #[cfg(all(not(test), target_os = "windows"))]
    {
        unsafe extern "system" {
            fn MessageBeep(u_type: u32) -> i32;
        }
        unsafe {
            MessageBeep(0xFFFF_FFFF);
        }
        true
    }
    #[cfg(all(not(test), not(any(target_os = "macos", target_os = "windows"))))]
    {
        false
    }
}

impl Drop for TerminalView {
    fn drop(&mut self) {
        self.cancel_command_run();
        if !self.session_id.is_empty()
            && let Some(backend) = &self.close_on_drop
        {
            let _ = backend.close_session(&self.session_id);
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{KeyContext, Keymap, Keystroke};

    use super::*;

    gpui_kit::actions!(terminal_view_tests, [MoveFocus]);

    #[test]
    fn only_generated_local_titles_follow_the_interface_language() {
        assert_eq!(terminal_title("Local Terminal", true), "本地终端");
        assert_eq!(terminal_title("Local #12", true), "本地终端 #12");
        assert_eq!(terminal_title("Local #team", true), "Local #team");
        assert_eq!(terminal_title("Local Terminal", false), "Local Terminal");
        assert_eq!(terminal_title("Local #12", false), "Local #12");
    }

    #[test]
    fn tab_keys_are_routed_to_the_terminal_when_it_has_focus() {
        let mut keymap = Keymap::new(vec![
            KeyBinding::new("tab", MoveFocus, Some("Root")),
            KeyBinding::new("shift-tab", MoveFocus, Some("Root")),
        ]);
        keymap.add_bindings(key_bindings());
        let contexts = [
            KeyContext::parse("Root").unwrap(),
            KeyContext::parse(TERMINAL_KEY_CONTEXT).unwrap(),
        ];

        for (key, expected) in [
            ("tab", b"\t".as_slice()),
            ("shift-tab", b"\x1b[Z".as_slice()),
        ] {
            let keys = [Keystroke::parse(key).unwrap()];
            assert_eq!(keymap.bindings_for_input(&keys, &contexts[..1]).0.len(), 1);

            let (bindings, pending) = keymap.bindings_for_input(&keys, &contexts);
            assert!(bindings.is_empty() && !pending);
            assert_eq!(
                encode_special_or_control_key(&keys[0].key, keys[0].modifiers, false, true)
                    .as_deref(),
                Some(expected),
            );
        }
    }

    #[test]
    fn option_as_meta_gates_alt_escape_prefixes() {
        let alt_b = Keystroke::parse("alt-b").unwrap();
        let alt_bs = Keystroke::parse("alt-backspace").unwrap();
        assert_eq!(
            encode_special_or_control_key(&alt_b.key, alt_b.modifiers, false, true).as_deref(),
            Some(b"\x1bb".as_slice())
        );
        assert_eq!(
            encode_special_or_control_key(&alt_b.key, alt_b.modifiers, false, false),
            None
        );
        assert_eq!(
            encode_special_or_control_key(&alt_bs.key, alt_bs.modifiers, false, true).as_deref(),
            Some(b"\x1b\x7f".as_slice())
        );
        assert_eq!(
            encode_special_or_control_key(&alt_bs.key, alt_bs.modifiers, false, false).as_deref(),
            Some(b"\x7f".as_slice())
        );
    }
}

#[cfg(test)]
mod mouse_tests;
