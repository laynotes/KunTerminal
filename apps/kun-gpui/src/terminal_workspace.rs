mod ai;
mod commands;
mod history;
mod files;
mod panel_scroll;
mod picker;
mod port_forward;
mod reconnect;
pub(crate) use reconnect::RetryDue;

use std::collections::HashMap;
use std::sync::Arc;

use async_channel::Receiver;
use gpui_kit::assets::IconName;
use gpui_kit::base::motion::{Presence, Transition};
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::menu::{ContextMenuExt, PopupMenuItem};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Icon, Selectable, Sizable, WindowExt};
use gpui_kit::{
    AnyElement, App, Context, CursorStyle, DragMoveEvent, Entity, KeyDownEvent, ScrollHandle,
    SharedString, WeakEntity, Window, div, prelude::*, px,
};
use kun_core::session::AttachedTerminal;
use kun_core::{CoreError, SessionBackend};
use kun_layout::{LayoutNode, PaneKind, SplitDirection};
use kun_proto::{CommandState, Connection, CustomCommand, SessionInfo};
use kun_terminal::{PtyError, PtyEvent, TerminalTransport};
use uuid::Uuid;

use crate::app::connections::ConnectedProfiles;
use crate::app::{KunTerminalApp, SIDEBAR_WIDTH};
use crate::persistence::{SavedBounds, SavedTab, SavedWindow, default_ai_width};
use crate::terminal_view::{
    BackgroundOutput, DetectedPortEvent, TerminalSessionStatus, TerminalView, terminal_title,
};
use crate::theme::{KunTheme, ThemeSkin, hsla_from_terminal_rgb};
use crate::views::connections::marks;
use crate::views::controls::{
    Button, action_button, icon_button, small_icon_button, toolbar_icon, warning_notification,
};
use ai::Copilot;
use commands::CommandPanel;
use panel_scroll::PanelScroll;
use picker::TerminalPicker;
use port_forward::PortForwardPanel;

pub struct TerminalTab {
    pub id: String,
    pub title: String,
    pub layout: LayoutNode,
    pub focused_pane_id: String,
}

impl TerminalTab {
    // Skip initial SSH handshakes. An unmeasured local pane can be started
    // later, even if its tab stayed hidden for the lifetime of this window.
    fn saved(&self) -> Option<SavedTab> {
        let mut layout = self.layout.clone();
        let mut focused_pane_id = self.focused_pane_id.clone();
        for id in layout.pane_ids() {
            if matches!(
                layout.pane_mut(&id),
                Some(LayoutNode::Pane {
                    session_id: None,
                    connection_id: Some(_),
                    ..
                })
            ) {
                if layout.close_pane(&id).1 {
                    return None;
                }
                if id == focused_pane_id {
                    focused_pane_id = layout.pane_ids().into_iter().next()?;
                }
            }
        }
        Some(SavedTab {
            id: self.id.clone(),
            title: self.title.clone(),
            layout,
            focused_pane_id,
        })
    }
}

fn pane_layout(id: &str, session_id: &str, connection_id: Option<&str>, title: &str) -> LayoutNode {
    LayoutNode::Pane {
        id: id.to_owned(),
        kind: PaneKind::Terminal,
        session_id: (!session_id.is_empty()).then(|| session_id.to_owned()),
        connection_id: connection_id.map(str::to_owned),
        title: Some(title.to_owned()),
    }
}

struct SplitDrag(String);

struct AiResize;

fn ai_width(requested: f32, available: f32) -> f32 {
    requested.clamp(300.0, (available - 180.0).clamp(300.0, 640.0))
}

struct SplitDragPreview;

impl Render for SplitDragPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

#[derive(Clone, Copy)]
enum TabAction {
    Duplicate,
    NewWindow,
    OpenSftp,
    OpenSftpDirectory,
    EnableDirectory,
    CloseLeft,
    CloseRight,
    CloseAll,
}

// In a split tab, show one indicator. A pending or failed connection takes
// precedence, but a closed sibling doesn't hide new output from a live pane.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum TabIndicator {
    Idle,
    Disconnected,
    Unread,
    Failed,
    Connecting,
}

impl TabIndicator {
    fn for_pane(view: &TerminalView) -> Self {
        match view.status {
            TerminalSessionStatus::Connecting if view.connection_id.is_some() => Self::Connecting,
            TerminalSessionStatus::Closed if view.session_id.is_empty() => Self::Failed,
            TerminalSessionStatus::Closed => Self::Disconnected,
            TerminalSessionStatus::Active if view.has_unread_output() => Self::Unread,
            _ => Self::Idle,
        }
    }

    fn accessible_label(self, label: &str) -> String {
        let state = match self {
            Self::Unread => "有新输出",
            Self::Disconnected => "已断开",
            Self::Failed => "连接失败",
            Self::Idle | Self::Connecting => return label.to_owned(),
        };
        format!("{label} · {}", crate::i18n::tr(state))
    }

    fn render(self, theme: &KunTheme) -> AnyElement {
        if self == Self::Connecting {
            return div()
                .size(px(12.0))
                .flex_shrink_0()
                .child(Spinner::new().with_size(px(12.0)).color(theme.warning_text()))
                .into_any_element();
        }

        // Keep the trailing space even when the dot is clear so tabs stay put.
        let dot = div().size(px(6.0)).flex_shrink_0().rounded_full();
        match self {
            Self::Unread => dot.bg(theme.accent_text()),
            Self::Disconnected => dot.border_1().border_color(theme.secondary_text()),
            Self::Failed => dot.bg(theme.error_text()),
            _ => dot,
        }.into_any_element()
    }
}

pub struct TerminalWorkspace {
    backend: Arc<dyn SessionBackend>,
    tabs: Vec<TerminalTab>,
    tab_scroll: ScrollHandle,
    active_tab_id: Option<String>,
    panes: HashMap<String, Entity<TerminalView>>,
    recovery: reconnect::Recovery,
    theme_skin: ThemeSkin,
    font_size: f32,
    font_family: String,
    is_port_forward_open: bool,
    is_commands_open: bool,
    is_ai_open: bool,
    ai_width: f32,
    port_forwards: PortForwardPanel,
    command_panel: CommandPanel,
    history: history::HistoryPanel,
    copilot: Copilot,
    picker: TerminalPicker,
    app: WeakEntity<KunTerminalApp>,
    on_log: Option<Box<dyn Fn(&str, crate::i18n::Message, &mut App) + 'static>>,
}

impl TerminalWorkspace {
    pub fn new(
        backend: Arc<dyn SessionBackend>,
        theme_skin: impl Into<ThemeSkin>,
        font_size: f32,
        custom_commands: CommandState,
        app: WeakEntity<KunTerminalApp>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            backend,
            tabs: Vec::new(),
            tab_scroll: ScrollHandle::new(),
            active_tab_id: None,
            panes: HashMap::new(),
            recovery: reconnect::Recovery::default(),
            theme_skin: theme_skin.into(),
            font_size,
            font_family: String::new(),
            is_port_forward_open: false,
            is_commands_open: false,
            is_ai_open: false,
            ai_width: default_ai_width(),
            port_forwards: PortForwardPanel::new(window, cx),
            command_panel: CommandPanel::new(custom_commands, window, cx),
            history: history::HistoryPanel::new(window, cx),
            copilot: Copilot::new(window, cx),
            picker: TerminalPicker::new(app.clone(), window, cx),
            app,
            on_log: None,
        }
    }

    pub fn set_on_log(&mut self, on_log: impl Fn(&str, crate::i18n::Message, &mut App) + 'static) {
        self.on_log = Some(Box::new(on_log));
    }

    pub fn tab_count(&self) -> usize {
        self.tabs.len()
    }

    pub fn set_theme_skin(&mut self, skin: ThemeSkin, cx: &mut Context<Self>) {
        self.theme_skin = skin;
        for pane in self.panes.values() {
            pane.update(cx, |view, cx| view.set_theme_skin(skin, cx));
        }
        cx.notify();
    }

    pub fn set_font_size(&mut self, font_size: f32, cx: &mut Context<Self>) {
        self.font_size = font_size.clamp(10.0, 32.0);
        for pane in self.panes.values() {
            pane.update(cx, |view, cx| view.set_font_size(self.font_size, cx));
        }
        cx.notify();
    }

    pub fn set_font_family(&mut self, font_family: &str, cx: &mut Context<Self>) {
        if self.font_family == font_family {
            return;
        }
        self.font_family = font_family.to_owned();
        for pane in self.panes.values() {
            pane.update(cx, |view, cx| view.set_font_family(font_family, cx));
        }
        cx.notify();
    }

    pub fn font_size(&self) -> f32 {
        self.font_size
    }

    pub fn open_new_local_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (pane_id, pane_entity) = self.spawn_local_pane(cx);

        let tab_num = self.tabs.len() + 1;
        let title = if tab_num == 1 {
            "Local Terminal".to_string()
        } else {
            format!("Local #{tab_num}")
        };

        self.insert_tab(pane_id, pane_entity, title, window, cx);
    }

    pub(crate) fn open_connecting_ssh(
        &mut self,
        connection: Connection,
        jump_notice: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (pane_id, pane) = self.spawn_connecting_ssh(connection, jump_notice, cx);
        let title = pane.read(cx).title.to_string();
        self.insert_tab(pane_id, pane, title, window, cx);
    }

    fn spawn_connecting_ssh(
        &self,
        connection: Connection,
        jump_notice: Option<String>,
        cx: &mut Context<Self>,
    ) -> (String, Entity<TerminalView>) {
        let address = format!("{}@{}", connection.username, connection.host);
        let title = if connection.name.trim().is_empty() {
            address.clone()
        } else {
            connection.name.trim().to_owned()
        };
        let info = SessionInfo {
            connection_id: connection.id.clone(),
            name: title,
            mode: "ssh".into(),
            ..SessionInfo::default()
        };
        let pane_id = format!("pane-{}", Uuid::new_v4());
        let pane = self.mount_pane(pane_id.clone(), info, Arc::new(DetachedTerminal), None, cx);
        let app = self.app.clone();
        let id = pane_id.clone();
        pane.update(cx, |view, cx| {
            let message = jump_notice.unwrap_or_else(|| {
                if crate::i18n::english() {
                    format!("Connecting to {address}…")
                } else {
                    format!("正在连接 {address}…")
                }
            });
            view.notice(&message, cx);
            view.on_first_layout(move |_, _, window, cx| {
                let _ = app.update(cx, |app, cx| {
                    app.connect_ssh_pane(id, connection, window, cx);
                });
            });
        });
        (pane_id, pane)
    }

    fn insert_tab(
        &mut self,
        pane_id: String,
        pane_entity: Entity<TerminalView>,
        title: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tab_id = format!("tab-{}", Uuid::new_v4());
        let pane = pane_entity.read(cx);
        let layout = pane_layout(&pane_id, &pane.session_id, pane.connection_id.as_deref(), &title);
        let focus = pane.focus_handle.clone();
        self.panes.insert(pane_id.clone(), pane_entity);
        self.tabs.push(TerminalTab {
            id: tab_id.clone(),
            title,
            layout,
            focused_pane_id: pane_id,
        });
        self.select_tab(Some(tab_id), cx);
        self.tab_scroll.scroll_to_item(self.tabs.len() - 1);
        window.focus(&focus, cx);
        cx.notify();
    }

    fn select_tab(&mut self, next: Option<String>, cx: &mut Context<Self>) {
        if self.active_tab_id == next {
            return;
        }
        for tab in &self.tabs {
            let visible = next.as_ref() == Some(&tab.id);
            // Initialize every restored tab once. Later switches only affect
            // the previous tab and the newly visible one, including all splits.
            if !visible && self.active_tab_id.as_ref().is_some_and(|id| id != &tab.id) {
                continue;
            }
            for id in tab.layout.pane_ids() {
                if let Some(pane) = self.panes.get(&id) {
                    pane.update(cx, |view, _| view.set_tab_visible(visible));
                }
            }
        }
        self.active_tab_id = next;
        if self.has_active_ssh_pane(cx) {
            self.port_forwards.clear_selected_connection();
        }
    }

    pub fn focus_active_terminal(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(index) = self
            .tabs
            .iter()
            .position(|tab| Some(&tab.id) == self.active_tab_id.as_ref())
        {
            self.tab_scroll.scroll_to_item(index);
        }
        if let Some(pane) = self.focused_pane_entity() {
            let fh = pane.read(cx).focus_handle.clone();
            window.focus(&fh, cx);
        }
    }

    pub(crate) fn focus_existing_session(
        &mut self,
        connection_id: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let existing = self.tabs.iter_mut().find_map(|tab| {
            tab.layout.pane_ids().into_iter().find_map(|pane_id| {
                let pane = self.panes.get(&pane_id)?.read(cx);
                let matches = pane.status != TerminalSessionStatus::Closed
                    && pane.connection_id.as_deref() == connection_id;
                if matches {
                    tab.focused_pane_id = pane_id;
                    Some(tab.id.clone())
                } else {
                    None
                }
            })
        });
        if let Some(tab_id) = existing {
            self.select_tab(Some(tab_id), cx);
            self.focus_active_terminal(window, cx);
            cx.notify();
            true
        } else {
            false
        }
    }

    pub(crate) fn ssh_profiles(&self, status: TerminalSessionStatus, cx: &App) -> Vec<String> {
        self.panes
            .values()
            .map(|pane| pane.read(cx))
            .filter(|view| view.status == status)
            .filter_map(|view| view.connection_id.clone())
            .collect()
    }

    pub(crate) fn is_connecting(&self, pane_id: &str, cx: &App) -> bool {
        self.panes
            .get(pane_id)
            .is_some_and(|pane| pane.read(cx).status == TerminalSessionStatus::Connecting)
    }

    pub(crate) fn pane_size(&self, pane_id: &str, cx: &App) -> Option<(u16, u16)> {
        self.panes.get(pane_id)?.read(cx).grid_size()
    }

    pub(crate) fn active_pane_id(&self) -> Option<&str> {
        let active_id = self.active_tab_id.as_deref()?;
        self.tabs
            .iter()
            .find(|tab| tab.id == active_id)
            .map(|tab| tab.focused_pane_id.as_str())
    }

    pub(crate) fn start_reconnect(
        &self,
        pane_id: &str,
        connection_id: &str,
        jump_notice: Option<&str>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(pane) = self.panes.get(pane_id) else {
            return false;
        };
        let view = pane.read(cx);
        if view.status != TerminalSessionStatus::Closed
            || (view.grid_size().is_none() && self.retry_token(pane_id).is_none())
            || view.connection_id.as_deref() != Some(connection_id)
        {
            return false;
        }
        pane.update(cx, |view, cx| {
            view.status = TerminalSessionStatus::Connecting;
            view.exit_reason = None;
            let notice = jump_notice.unwrap_or_else(|| crate::i18n::tr("正在重新连接 SSH…"));
            view.notice(notice, cx);
        });
        cx.notify();
        true
    }

    pub(crate) fn ssh_connecting_notice(&self, pane_id: &str, notice: &str, cx: &mut Context<Self>) {
        if let Some(pane) = self.panes.get(pane_id) {
            let is_connecting = pane.read(cx).status == TerminalSessionStatus::Connecting;
            if is_connecting {
                pane.update(cx, |view, cx| view.notice(notice, cx));
                cx.notify();
            }
        }
    }

    pub(crate) fn ssh_failed(&self, pane_id: &str, notice: &str, cx: &mut Context<Self>) {
        if let Some(pane) = self.panes.get(pane_id) {
            pane.update(cx, |view, cx| {
                view.pending_directory = None;
                view.status = TerminalSessionStatus::Closed;
                view.notice(&format!("{notice} · {}", crate::i18n::tr("按 Enter 重连")), cx);
            });
            cx.notify();
        }
    }

    pub(crate) fn attach_pane(
        &mut self,
        pane_id: &str,
        (info, transport, rx): AttachedTerminal,
        login: Result<Option<CustomCommand>, CoreError>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(pane) = self.panes.get(pane_id) else { return false };
        let view = pane.read(cx);
        let connection = (info.mode == "ssh").then_some(info.connection_id.as_str());
        if view.status != TerminalSessionStatus::Connecting
            || view.connection_id.as_deref() != connection
        {
            return false;
        }
        let Some(LayoutNode::Pane { session_id, .. }) = self.tabs.iter_mut()
            .find_map(|tab| tab.layout.pane_mut(pane_id)) else { return false };
        *session_id = Some(info.id.clone());
        self.recovery.attached(pane_id, &info);
        pane.update(cx, |view, cx| {
            view.attach_session(info.id, info.os_type, transport, rx, cx);
            if connection.is_some() {
                match login {
                    Ok(Some(command)) => view.start_login_command(command, cx),
                    Ok(None) => view.start_pending_directory(cx),
                    Err(err) => view.notice(&crate::i18n::error(&err), cx),
                }
            }
        });
        cx.notify();
        true
    }

    fn spawn_local_pane(
        &self,
        cx: &mut Context<Self>,
    ) -> (String, Entity<TerminalView>) {
        let pane_id = format!("pane-{}", Uuid::new_v4());
        let view = self.mount_local_pane(pane_id.clone(), cx);
        (pane_id, view)
    }

    fn mount_local_pane(&self, id: String, cx: &mut Context<Self>) -> Entity<TerminalView> {
        let info = SessionInfo {
            name: "Local Terminal".into(),
            mode: "local".into(),
            ..SessionInfo::default()
        };
        let pane = self.mount_pane(id.clone(), info, Arc::new(DetachedTerminal), None, cx);
        let workspace = cx.weak_entity();
        pane.update(cx, |view, _| {
            view.on_first_layout(move |cols, rows, _, cx| {
                let _ = workspace.update(cx, |ws, cx| {
                    if ws.is_connecting(&id, cx) {
                        ws.start_local_session(id, cols, rows, cx);
                    }
                });
            });
        });
        pane
    }

    fn start_local_session(&self, id: String, cols: u16, rows: u16, cx: &mut Context<Self>) {
        let backend = self.backend.clone();
        let worker = backend.clone();
        let work = cx.background_spawn(async move { worker.create_local_session(cols, rows) });
        cx.spawn(async move |this, cx| {
            match work.await {
                Ok((info, transport, rx)) => {
                    let session = info.id.clone();
                    let attached = this.update(cx, |ws, cx| {
                        let attached = ws.attach_pane(&id, (info, transport, rx), Ok(None), cx);
                        if attached {
                            ws.emit_log("success", "已启动本地终端会话", cx);
                        }
                        attached
                    });
                    if !matches!(attached, Ok(true)) {
                        // The pane or its window closed before the shell started.
                        let _ = backend.close_session(&session);
                    }
                }
                Err(err) => {
                    let _ = this.update(cx, |ws, cx| {
                        if let Some(pane) = ws.panes.get(&id) {
                            let message = crate::i18n::Message::Failure("创建本地终端失败。", err.to_string());
                            pane.update(cx, |view, cx| view.local_start_failed(&message.text(), cx));
                            ws.emit_log("danger", message, cx);
                            cx.notify();
                        }
                    });
                }
            }
        }).detach();
    }

    fn mount_pane(
        &self,
        pane_id: String,
        info: SessionInfo,
        transport: Arc<dyn TerminalTransport>,
        rx: Option<Receiver<PtyEvent>>,
        cx: &mut Context<Self>,
    ) -> Entity<TerminalView> {
        let theme_skin = self.theme_skin;
        let font_size = self.font_size;
        let workspace_entity = cx.entity().downgrade();
        let closed_pane = pane_id.clone();

        let pane = cx.new(|cx| {
            let mut view = TerminalView::new(
                info.id,
                pane_id,
                info.name,
                (info.mode == "ssh").then_some(info.connection_id),
                transport,
                theme_skin,
                font_size,
                cx,
            );
            if let Some(rx) = rx {
                view.start_output(rx, true, cx);
            }
            view.set_font_family(&self.font_family, cx);
            view.shell_os = info.os_type;
            if !self.backend.is_daemon() {
                view.set_close_on_drop(Arc::clone(&self.backend));
            }
            view.set_on_state_change(move |session_id, cx| {
                if let Some(ws) = workspace_entity.upgrade() {
                    ws.update(cx, |ws, cx| {
                        let _ = ws.backend.close_session(session_id);
                        ConnectedProfiles::refresh(cx);
                        cx.notify();
                    });
                    // The terminal is still mutably borrowed in mark_closed.
                    let pane = closed_pane.clone();
                    let session = session_id.to_owned();
                    let weak = ws.downgrade();
                    cx.defer(move |cx| {
                        let _ = weak.update(cx, |ws, cx| ws.on_session_exit(&pane, &session, cx));
                    });
                }
            });
            view
        });
        // Only the first unseen batch needs to invalidate the tab header.
        cx.subscribe(&pane, |_, _, _: &BackgroundOutput, cx| cx.notify()).detach();
        cx.subscribe(&pane, |ws, _, _: &crate::terminal_view::history::HistoryActivity, cx| {
            if ws.history.open { cx.notify(); }
        }).detach();
        cx.subscribe(&pane, |ws, _, event: &DetectedPortEvent, cx| {
            ws.record_detected_port(event, cx);
        })
        .detach();
        pane
    }

    pub(crate) fn layout(&self, id: String, bounds: SavedBounds) -> SavedWindow {
        let tabs: Vec<_> = self.tabs.iter().filter_map(TerminalTab::saved).collect();
        let active = self
            .active_tab_id
            .clone()
            .filter(|id| tabs.iter().any(|tab| &tab.id == id));
        SavedWindow {
            id,
            bounds: Some(bounds),
            tabs,
            active,
            ai_width: self.ai_width,
        }
    }

    pub(crate) fn restore(&mut self, saved: SavedWindow, window: &mut Window, cx: &mut Context<Self>) {
        self.ai_width = saved.ai_width.clamp(300.0, 640.0);
        if !self.backend.is_daemon() {
            cx.notify();
            return;
        }
        for item in saved.tabs {
            let mut tab = TerminalTab { id: item.id, title: item.title, layout: item.layout, focused_pane_id: item.focused_pane_id };
            for id in tab.layout.pane_ids() {
                let Some(LayoutNode::Pane { session_id, connection_id, title, .. }) = tab.layout.pane_mut(&id) else { continue };
                let session = session_id.as_deref()
                    .filter(|id| !id.is_empty())
                    .and_then(|id| self.backend.attach_terminal(id).ok());
                let (info, transport, rx) = match session {
                    Some(session) => session,
                    None if connection_id.is_none() => {
                        *session_id = None;
                        let view = self.mount_local_pane(id.clone(), cx);
                        self.panes.insert(id, view);
                        continue;
                    }
                    None => {
                        let (sender, receiver) = async_channel::bounded(1);
                        let _ = sender.try_send(PtyEvent::Exit("disconnected".into()));
                        let info = SessionInfo {
                            id: session_id.clone().unwrap_or_default(),
                            name: title.clone().unwrap_or_else(|| tab.title.clone()),
                            connection_id: connection_id.clone().unwrap_or_default(),
                            mode: "ssh".into(),
                            ..SessionInfo::default()
                        };
                        (info, Arc::new(DetachedTerminal) as Arc<dyn TerminalTransport>, receiver)
                    }
                };
                *session_id = Some(info.id.clone());
                self.recovery.attached(&id, &info);
                let view = self.mount_pane(id.clone(), info, transport, Some(rx), cx);
                self.panes.insert(id, view);
            }
            let panes = tab.layout.pane_ids();
            if let Some(first) = panes.first() {
                if !panes.contains(&tab.focused_pane_id) { tab.focused_pane_id = first.clone(); }
                self.tabs.push(tab);
            }
        }
        let active = saved.active.filter(|id| self.tabs.iter().any(|tab| &tab.id == id))
            .or_else(|| self.tabs.first().map(|tab| tab.id.clone()));
        self.select_tab(active, cx);
        self.focus_active_terminal(window, cx);
        cx.notify();
    }

    pub fn split_focused_pane(
        &mut self,
        direction: SplitDirection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self
            .tabs
            .iter()
            .position(|tab| Some(&tab.id) == self.active_tab_id.as_ref())
        else {
            return;
        };
        let Some(source) = self.panes.get(&self.tabs[index].focused_pane_id) else {
            return;
        };

        // Older layouts may contain local and remote panes in the same tab.
        let connection = match source.read(cx).connection_id.as_deref() {
            Some(id) => {
                let Ok(Some(connection)) = self.app.read_with(cx, |app, _| {
                    let conn = app.saved_ssh_connection(id)?;
                    let jump_notice = app.resolved_jump_connecting_notice(&conn);
                    Some((conn, jump_notice))
                }) else {
                    window.push_notification(
                        warning_notification(
                            crate::i18n::tr("找不到当前窗格的 SSH 连接配置，无法分屏。"),
                            cx,
                        ),
                        cx,
                    );
                    return;
                };
                Some(connection)
            }
            None => None,
        };
        let (pane_id, entity) = match connection {
            Some((conn, jump_notice)) => self.spawn_connecting_ssh(conn, jump_notice, cx),
            None => self.spawn_local_pane(cx),
        };
        let pane = entity.read(cx);
        let node = pane_layout(
            &pane_id,
            &pane.session_id,
            pane.connection_id.as_deref(),
            &pane.title,
        );
        let tab = &mut self.tabs[index];
        if !tab.layout.split_pane(&tab.focused_pane_id, direction, node) {
            if !pane.session_id.is_empty() {
                let _ = self.backend.close_session(&pane.session_id);
            }
            return;
        }
        tab.focused_pane_id = pane_id.clone();
        let focus = pane.focus_handle.clone();
        self.panes.insert(pane_id.clone(), entity);
        window.focus(&focus, cx);

        self.emit_log(
            "info",
            match direction {
                SplitDirection::Horizontal => "已水平分屏终端",
                SplitDirection::Vertical => "已垂直分屏终端",
            },
            cx,
        );
        cx.notify();
    }

    fn remove_pane(&mut self, pane_id: &str, cx: &mut App) {
        self.recovery.remove(pane_id);
        if let Some(pane) = self.panes.remove(pane_id) {
            let session_id = &pane.read(cx).session_id;
            if !session_id.is_empty() {
                let _ = self.backend.close_session(session_id);
                if pane.read(cx).connection_id.is_some() {
                    ConnectedProfiles::refresh(cx);
                }
            }
        }
    }

    pub fn close_pane(&mut self, pane_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.remove_pane(pane_id, cx);
        let mut tab_to_remove = None;
        for (idx, tab) in self.tabs.iter_mut().enumerate() {
            let (removed, empty) = tab.layout.close_pane(pane_id);
            if removed {
                if empty {
                    tab_to_remove = Some(idx);
                } else if tab.focused_pane_id == pane_id {
                    if let Some(next_id) = tab.layout.pane_ids().into_iter().next() {
                        tab.focused_pane_id = next_id;
                    }
                }
                break;
            }
        }

        if let Some(idx) = tab_to_remove {
            let removed_tab = self.tabs.remove(idx);
            if self.active_tab_id.as_deref() == Some(removed_tab.id.as_str()) {
                let next_idx = idx.min(self.tabs.len().saturating_sub(1));
                self.select_tab(self.tabs.get(next_idx).map(|t| t.id.clone()), cx);
            }
        }

        self.focus_active_terminal(window, cx);
        cx.notify();
    }

    pub fn close_tab(&mut self, tab_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pos) = self.tabs.iter().position(|t| t.id == tab_id) else {
            return;
        };
        let tab = self.tabs.remove(pos);
        for pane_id in tab.layout.pane_ids() {
            self.remove_pane(&pane_id, cx);
        }
        if self.active_tab_id.as_deref() == Some(tab_id) {
            let next_idx = pos.min(self.tabs.len().saturating_sub(1));
            self.select_tab(self.tabs.get(next_idx).map(|t| t.id.clone()), cx);
        }
        self.focus_active_terminal(window, cx);
        cx.notify();
    }

    fn handle_tab_action(&mut self, id: &str, action: TabAction, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.tabs.iter().position(|tab| tab.id == id) else { return };
        match action {
            TabAction::EnableDirectory => {
                self.select_tab(Some(id.to_owned()), cx);
                self.focus_active_terminal(window, cx);
                self.setup_history_integration(window, cx);
                cx.notify();
            }
            TabAction::OpenSftp | TabAction::OpenSftpDirectory => {
                self.open_tab_files(
                    index,
                    matches!(action, TabAction::OpenSftpDirectory),
                    window,
                    cx,
                );
            }
            TabAction::Duplicate | TabAction::NewWindow => {
                let tab = &self.tabs[index];
                let profile = self.panes.get(&tab.focused_pane_id).and_then(|pane| pane.read(cx).connection_id.clone());
                if matches!(action, TabAction::NewWindow) {
                    cx.defer(move |cx| crate::open_terminal_window(profile, cx));
                } else if let Some(profile) = profile {
                    let app = self.app.clone();
                    window.defer(cx, move |window, cx| {
                        let _ = app.update(cx, |app, cx| app.duplicate_terminal(&profile, window, cx));
                    });
                } else {
                    self.open_new_local_tab(window, cx);
                }
            }
            TabAction::CloseLeft | TabAction::CloseRight | TabAction::CloseAll => {
                let selected = match action {
                    TabAction::CloseLeft => &self.tabs[..index],
                    TabAction::CloseRight => &self.tabs[index + 1..],
                    _ => &self.tabs,
                };
                let ids: Vec<_> = selected.iter().map(|tab| tab.id.clone()).collect();
                for id in ids {
                    self.close_tab(&id, window, cx);
                }
            }
        }
    }

    fn focused_pane_entity(&self) -> Option<Entity<TerminalView>> {
        self.panes.get(self.active_pane_id()?).cloned()
    }

    fn emit_log(&self, level: &str, msg: impl Into<crate::i18n::Message>, cx: &mut Context<Self>) {
        if let Some(cb) = &self.on_log {
            cb(level, msg.into(), cx);
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let ks = &event.keystroke;
        if ks.key == "escape"
            && ks.modifiers == Default::default()
            && let Some(pane) = self.focused_pane_entity()
            && pane.read(cx).focus_handle.is_focused(window)
            && self.cancel_retry(&pane.read(cx).pane_id.clone(), cx)
        {
            cx.stop_propagation();
            return;
        }
        if ks.key == "enter" && ks.modifiers == Default::default()
            && let Some(pane) = self.focused_pane_entity()
        {
            let pane = pane.read(cx);
            if pane.status == TerminalSessionStatus::Closed && pane.focus_handle.is_focused(window)
                && let Some(connection_id) = pane.connection_id.clone()
            {
                let pane_id = pane.pane_id.clone();
                let app = self.app.clone();
                window.defer(cx, move |window, cx| {
                    let _ = app.update(cx, |app, cx| {
                        app.reconnect_terminal(pane_id, &connection_id, window, cx);
                    });
                });
                cx.stop_propagation();
                return;
            }
        }
        if ks.modifiers.platform && !ks.modifiers.control && !ks.modifiers.alt {
            match ks.key.as_str() {
                "=" | "+" | "-" | "0" => {
                    let size = match ks.key.as_str() {
                        "-" => self.font_size - 1.0,
                        "0" => 14.0,
                        _ => self.font_size + 1.0,
                    };
                    let app = self.app.clone();
                    cx.defer(move |cx| {
                        let _ = app.update(cx, |app, cx| app.set_terminal_font_size(size, cx));
                    });
                    cx.stop_propagation();
                }
                "t" => {
                    self.open_new_local_tab(window, cx);
                    cx.stop_propagation();
                }
                "w" => {
                    if let Some(active_id) = self.active_tab_id.clone() {
                        if let Some(tab) = self.tabs.iter().find(|t| t.id == active_id) {
                            let pane_ids = tab.layout.pane_ids();
                            if pane_ids.len() > 1 {
                                let target = tab.focused_pane_id.clone();
                                self.close_pane(&target, window, cx);
                            } else {
                                self.close_tab(&active_id, window, cx);
                            }
                        }
                    }
                    cx.stop_propagation();
                }
                _ => {}
            }
        }
    }

    fn production_profile(&self, id: Option<&str>, cx: &App) -> bool {
        id.is_some_and(|id| {
            self.app
                .read_with(cx, |app, _| app.is_production(id))
                .unwrap_or(false)
        })
    }

    fn render_header(
        &self,
        theme: &KunTheme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let active_id = self.active_tab_id.as_deref();

        div()
            .h(px(36.0))
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .bg(theme.surface)
            .border_b_1()
            .border_color(theme.line)
            .flex_shrink_0()
            .child(
                div()
                    .id("terminal-tabs")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .items_stretch()
                    .overflow_x_scroll()
                    .track_scroll(&self.tab_scroll)
                    .scrollbar_width(px(0.0))
                    .children(self.tabs.iter().enumerate().map(|(index, tab)| {
                        let is_active = Some(tab.id.as_str()) == active_id;
                        let pane_ids = tab.layout.pane_ids();
                        let split_suffix = if pane_ids.len() > 1 {
                            format!(" [{}]", pane_ids.len())
                        } else {
                            String::new()
                        };
                        let indicator = pane_ids.iter()
                            .filter_map(|id| self.panes.get(id))
                            .map(|pane| TabIndicator::for_pane(pane.read(cx)))
                            .max()
                            .unwrap_or(TabIndicator::Idle);
                        let local = pane_ids.iter().all(|id| {
                            self.panes.get(id).is_some_and(|pane| pane.read(cx).connection_id.is_none())
                        });
                        let production = pane_ids.iter().any(|id| {
                            self.panes.get(id).is_some_and(|pane| {
                                self.production_profile(pane.read(cx).connection_id.as_deref(), cx)
                            })
                        });
                        let title = terminal_title(&tab.title, local);
                        let label = if indicator == TabIndicator::Connecting {
                            format!("{title}{split_suffix} · {}", crate::i18n::tr("连接中..."))
                        } else {
                            format!("{title}{split_suffix}")
                        };
                        let mut accessible = indicator.accessible_label(&label);
                        if production {
                            accessible = format!("{} · {accessible}", marks::production_label());
                        }
                        let exit_summary = if indicator == TabIndicator::Disconnected {
                            let reasons = pane_ids.iter().enumerate().filter_map(|(index, id)| {
                                let view = self.panes.get(id)?.read(cx);
                                let reason = view.exit_reason.as_deref()?;
                                let text = crate::terminal_view::session_ended(reason, false);
                                Some(if pane_ids.len() > 1 {
                                    format!("#{} · {text}", index + 1)
                                } else {
                                    text
                                })
                            }).collect::<Vec<_>>().join("\n");
                            (!reasons.is_empty()).then_some(reasons)
                        } else {
                            None
                        };
                        if let Some(summary) = &exit_summary {
                            accessible.push_str(" · ");
                            accessible.push_str(summary);
                        }
                        let tab_id_click = tab.id.clone();
                        let tab_id_close = tab.id.clone();
                        let tab_id_menu = tab.id.clone();
                        let workspace = cx.weak_entity();
                        let has_right = index + 1 < self.tabs.len();

                        div()
                            .id(SharedString::from(format!("term-tab-{}", tab.id)))
                            .group("terminal-tab")
                            .relative()
                            .role(gpui_kit::Role::Tab)
                            .aria_label(accessible)
                            .when_some(exit_summary, |el, reason| {
                                el.tooltip(move |window, cx| {
                                    Tooltip::new(reason.clone()).build(window, cx)
                                })
                            })
                            .aria_selected(is_active)
                            .tab_index(0)
                            .focus_visible(|el| el.bg(theme.primary_soft))
                            .h(px(36.0))
                            .pl(px(8.0))
                            .pr(px(12.0))
                            .max_w(px(300.0))
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .flex_shrink_0()
                            .cursor_pointer()
                            .border_r_1()
                            .border_color(theme.line)
                            .when(is_active, |el| {
                                el.bg(theme.canvas)
                                    .text_color(theme.text)
                                    .child(
                                        div().absolute().top_0().left_0().w_full()
                                            .h(px(2.0)).bg(if production { theme.danger } else { theme.primary }),
                                    )
                            })
                            .when(!is_active, |el| {
                                el.bg(theme.surface)
                                    .text_color(theme.muted_strong)
                                    .hover(|h| h.bg(theme.surface_hover).text_color(theme.text))
                            })
                            .active(|h| h.bg(theme.primary_soft))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.select_tab(Some(tab_id_click.clone()), cx);
                                this.focus_active_terminal(window, cx);
                                cx.notify();
                            }))
                            .context_menu(move |menu, _, cx| {
                                let files = workspace.read_with(cx, |ws, cx| {
                                    ws.tab_file_actions(&tab_id_menu, cx)
                                }).ok().flatten();
                                let item = |label: &'static str, action, enabled: bool| {
                                    let id = tab_id_menu.clone();
                                    let workspace = workspace.clone();
                                    PopupMenuItem::new(label).disabled(!enabled).on_click(move |_, window, cx| {
                                        let _ = workspace.update(cx, |this, cx| this.handle_tab_action(&id, action, window, cx));
                                    })
                                };
                                menu.item(item(crate::i18n::tr("复制终端标签"), TabAction::Duplicate, true))
                                    .item(item(crate::i18n::tr("在新窗口打开"), TabAction::NewWindow, true))
                                    .when_some(files, |menu, (has_cwd, can_integrate)| {
                                        menu.separator()
                                            .item(item(crate::i18n::tr("打开服务器文件（SFTP）"), TabAction::OpenSftp, true))
                                            .item(if has_cwd {
                                                item(crate::i18n::tr("在 SFTP 中打开当前目录"), TabAction::OpenSftpDirectory, true)
                                            } else {
                                                item(crate::i18n::tr("启用 Bash / Zsh 目录联动…"), TabAction::EnableDirectory, can_integrate)
                                            })
                                    })
                                    .separator()
                                    .item(item(crate::i18n::tr("关闭左侧标签"), TabAction::CloseLeft, index > 0))
                                    .item(item(crate::i18n::tr("关闭右侧标签"), TabAction::CloseRight, has_right))
                                    .item(item(crate::i18n::tr("关闭所有标签"), TabAction::CloseAll, true))
                            })
                            .child(
                                small_icon_button(
                                    SharedString::from(format!("term-tab-close-{}", tab.id)),
                                    IconName::X,
                                    crate::i18n::tr("关闭标签"),
                                )
                                .flex_shrink_0()
                                .text_color(theme.secondary_text())
                                .opacity(0.60)
                                .group_hover("terminal-tab", |el| el.opacity(1.0))
                                .focus_visible(|el| el.opacity(1.0))
                                .on_click(cx.listener(
                                    move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.close_tab(&tab_id_close, window, cx);
                                    },
                                )),
                            )
                            .when(production, |el| {
                                el.child(marks::production_badge(
                                    format!("prod-tab-{}", tab.id),
                                    theme,
                                ))
                            })
                            .child(
                                div()
                                    .min_w_0()
                                    .text_xs()
                                    .font_family("monospace")
                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    .truncate()
                                    .child(label),
                            )
                            .child(indicator.render(theme))
                    }))
                    .child(self.picker.render(theme, window, cx)),
            )
            .child(
                div()
                    .h_full()
                    .px(px(8.0))
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .flex_shrink_0()
                    .when(!self.tabs.is_empty(), |el| {
                        el.child(
                            header_icon_btn(
                                "split-horizontal-btn",
                                IconName::Columns2,
                                crate::i18n::tr("左右分屏"),
                                false,
                                theme,
                            )
                            .on_click(cx.listener(
                                |this, _, window, cx| {
                                    this.split_focused_pane(SplitDirection::Horizontal, window, cx);
                                },
                            )),
                        )
                        .child(
                            header_icon_btn(
                                "split-vertical-btn",
                                IconName::Rows2,
                                crate::i18n::tr("上下分屏"),
                                false,
                                theme,
                            )
                            .on_click(cx.listener(
                                |this, _, window, cx| {
                                    this.split_focused_pane(SplitDirection::Vertical, window, cx);
                                },
                            )),
                        )
                        .child(
                            div()
                                .w(px(1.0))
                                .h(px(14.0))
                                .mx(px(2.0))
                                .bg(theme.line),
                        )
                    })
                    .child(
                        header_icon_btn(
                            "toggle-port-forward-btn",
                            IconName::ArrowLeftRight,
                            crate::i18n::tr("端口转发"),
                            self.is_port_forward_open,
                            theme,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.is_port_forward_open = !this.is_port_forward_open;
                            if this.is_port_forward_open {
                                this.history.open = false;
                                this.is_commands_open = false;
                                this.is_ai_open = false;
                            }
                            this.sync_port_forward_ticker(cx);
                            this.focus_active_terminal(window, cx);
                            cx.notify();
                        }))
                        .aria_expanded(self.is_port_forward_open),
                    )
                    .child(
                        header_icon_btn(
                            "toggle-history-btn",
                            IconName::ClockArrowLeft,
                            history::title(),
                            self.history.open,
                            theme,
                        )
                        .on_click(
                            cx.listener(|this, _, window, cx| this.toggle_history(window, cx)),
                        )
                        .aria_expanded(self.history.open),
                    )
                    .child(
                        header_icon_btn(
                            "toggle-commands-btn",
                            IconName::SquareTerminal,
                            crate::i18n::tr("快捷命令"),
                            self.is_commands_open,
                            theme,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.is_commands_open = !this.is_commands_open;
                            if this.is_commands_open {
                                this.history.open = false;
                                this.is_port_forward_open = false;
                                this.is_ai_open = false;
                                this.sync_port_forward_ticker(cx);
                                this.focus_command_search(window, cx);
                            } else {
                                this.focus_active_terminal(window, cx);
                            }
                            cx.notify();
                        }))
                        .aria_expanded(self.is_commands_open),
                    )
                    .child(
                        header_icon_btn(
                            "toggle-ai-btn",
                            IconName::Bot,
                            crate::i18n::tr("AI 助手"),
                            self.is_ai_open,
                            theme,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.is_ai_open = !this.is_ai_open;
                            if this.is_ai_open {
                                this.history.open = false;
                                this.is_port_forward_open = false;
                                this.is_commands_open = false;
                                this.sync_port_forward_ticker(cx);
                                this.focus_ai_input(window, cx);
                            } else {
                                this.focus_active_terminal(window, cx);
                            }
                            cx.notify();
                        }))
                        .aria_expanded(self.is_ai_open),
                    ),
            )
    }

    fn render_layout_node(
        &self,
        node: &LayoutNode,
        focused_pane_id: &str,
        multi_pane: bool,
        theme: &KunTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match node {
            LayoutNode::Pane { id, title, connection_id, .. } => {
                let is_focused = id == focused_pane_id;
                let Some(pane_entity) = self.panes.get(id).cloned() else {
                    return div().flex_1().bg(theme.canvas).into_any_element();
                };
                let pane_id_focus = id.clone();
                let pane_id_close = id.clone();
                let pane_title = title.as_deref()
                    .map(|title| terminal_title(title, connection_id.is_none()))
                    .unwrap_or_else(|| crate::i18n::tr("终端").into());

                div()
                    .group("terminal-pane")
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .on_any_mouse_down(cx.listener(
                        move |this, event: &gpui_kit::MouseDownEvent, window, cx| {
                            if matches!(event.button, gpui_kit::MouseButton::Left | gpui_kit::MouseButton::Right)
                                && let Some(active_id) = this.active_tab_id.as_deref()
                                && let Some(tab) = this.tabs.iter_mut().find(|t| t.id == active_id)
                            {
                                tab.focused_pane_id = pane_id_focus.clone();
                                if this.has_active_ssh_pane(cx) {
                                    this.port_forwards.clear_selected_connection();
                                }
                                this.focus_active_terminal(window, cx);
                                cx.notify();
                            }
                        },
                    ))
                    .when(multi_pane, |el| {
                        let production = self.production_profile(connection_id.as_deref(), cx);
                        el.child(
                            div()
                                .relative()
                                .h(px(28.0))
                                .flex_shrink_0()
                                .px(px(8.0))
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .bg(if is_focused {
                                    theme.surface.blend(theme.primary.opacity(0.05))
                                } else {
                                    theme.surface
                                })
                                .border_b_1()
                                .border_color(theme.line_soft)
                                .when(is_focused, |el| {
                                    el.child(
                                        div()
                                            .absolute()
                                            .left(px(2.0))
                                            .top(px(7.0))
                                            .w(px(2.0))
                                            .h(px(14.0))
                                            .rounded_full()
                                            .bg(theme.primary),
                                    )
                                })
                                .when(production, |el| {
                                    el.child(marks::production_badge(
                                        format!("prod-pane-{id}"),
                                        theme,
                                    ))
                                })
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_xs()
                                        .text_color(if is_focused {
                                            theme.accent_text()
                                        } else {
                                            theme.secondary_text()
                                        })
                                        .child(pane_title),
                                )
                                .child(
                                    small_icon_button(
                                        SharedString::from(format!("close-pane-{id}")),
                                        IconName::X,
                                        crate::i18n::tr("关闭窗格"),
                                    )
                                    .text_color(theme.secondary_text())
                                    .opacity(if is_focused { 0.65 } else { 0.0 })
                                    .group_hover("terminal-pane", |el| el.opacity(1.0))
                                    .focus_visible(|el| el.opacity(1.0))
                                    .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                                    .on_click(cx.listener(
                                        move |this, _, window, cx| {
                                            cx.stop_propagation();
                                            this.close_pane(&pane_id_close, window, cx);
                                        },
                                    )),
                                ),
                        )
                    })
                    .child(div().flex_1().min_w_0().min_h_0().child(pane_entity))
                    .children(self.retry_bar(id, theme, cx))
                    .into_any_element()
            }
            LayoutNode::Split {
                id,
                direction,
                ratio,
                first,
                second,
            } => {
                let first_el =
                    self.render_layout_node(first, focused_pane_id, multi_pane, theme, cx);
                let second_el =
                    self.render_layout_node(second, focused_pane_id, multi_pane, theme, cx);

                let axis = *direction;
                let split_id = id.clone();
                let handle_width = px(7.0);
                div().flex_1().min_w_0().min_h_0().flex()
                    .when(axis == SplitDirection::Vertical, |el| el.flex_col())
                    .on_drag_move(cx.listener(move |this, event: &DragMoveEvent<SplitDrag>, _, cx| {
                        if event.drag(cx).0 != split_id {
                            return;
                        }
                        let delta = event.event.position - event.bounds.origin;
                        let (offset, extent) = if axis == SplitDirection::Horizontal {
                            (delta.x, event.bounds.size.width)
                        } else {
                            (delta.y, event.bounds.size.height)
                        };
                        if extent > handle_width
                            && let Some(tab) = this.tabs.iter_mut().find(|tab| Some(&tab.id) == this.active_tab_id.as_ref())
                        {
                            tab.layout.resize_split(&split_id, (offset - handle_width / 2.0) / (extent - handle_width));
                            cx.notify();
                        }
                    }))
                    .child(div().min_w_0().min_h_0().flex().flex_basis(px(0.0)).flex_grow(*ratio).child(first_el))
                    .child(
                        div()
                            .id(SharedString::from(format!("divider-{id}")))
                            .group("split-handle")
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(hsla_from_terminal_rgb(theme.terminal.background))
                            .hover(|el| el.bg(theme.primary.opacity(0.10)))
                            .when(axis == SplitDirection::Horizontal, |el| {
                                el.w(handle_width).cursor(CursorStyle::ResizeLeftRight)
                            })
                            .when(axis == SplitDirection::Vertical, |el| {
                                el.h(handle_width).cursor(CursorStyle::ResizeUpDown)
                            })
                            .child(
                                div()
                                    .bg(theme.line)
                                    .group_hover("split-handle", |el| el.bg(theme.primary))
                                    .when(axis == SplitDirection::Horizontal, |el| el.w(px(1.0)).h_full())
                                    .when(axis == SplitDirection::Vertical, |el| el.h(px(1.0)).w_full()),
                            )
                            .on_drag(SplitDrag(id.clone()), |_, _, _, cx| cx.new(|_| SplitDragPreview)),
                    )
                    .child(div().min_w_0().min_h_0().flex().flex_basis(px(0.0)).flex_grow(1.0 - ratio).child(second_el))
                    .into_any_element()
            }
            LayoutNode::Tabs {
                children, active, ..
            } => {
                if let Some(child) = children.get(*active).or_else(|| children.first()) {
                    self.render_layout_node(child, focused_pane_id, multi_pane, theme, cx)
                } else {
                    div().flex_1().bg(theme.canvas).into_any_element()
                }
            }
        }
    }

}

struct DetachedTerminal;

impl TerminalTransport for DetachedTerminal {
    fn write(&self, _: &[u8]) -> Result<(), PtyError> { Err(PtyError::Write(crate::i18n::tr("会话已关闭").into())) }
    fn resize(&self, _: u16, _: u16) -> Result<(), PtyError> { Ok(()) }
    fn close(&self) {}
}

fn header_icon_btn(
    id: &'static str,
    icon: IconName,
    label: &'static str,
    active: bool,
    theme: &KunTheme,
) -> Button {
    toolbar_icon(icon_button(id, icon, label), theme, theme.text)
        .border_1()
        .selected(active)
        .when(!active, |el| el.border_color(gpui_kit::transparent_black()))
        .when(active, |el| {
            el.border_color(theme.primary)
                .bg(theme.primary_soft)
                .text_color(theme.accent_text())
        })
}

impl Render for TerminalWorkspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = KunTheme::for_skin(self.theme_skin);
        let active_tab = self
            .active_tab_id
            .as_deref()
            .and_then(|id| self.tabs.iter().find(|t| t.id == id));

        let available = f32::from(window.viewport_size().width) - SIDEBAR_WIDTH;
        let content = match active_tab {
            Some(tab) => self.render_layout_node(
                &tab.layout,
                &tab.focused_pane_id,
                tab.layout.pane_ids().len() > 1,
                &theme,
                cx,
            ),
            None => div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(14.0))
                .child(
                    div()
                        .size(px(64.0))
                        .rounded(px(16.0))
                        .border_1()
                        .border_color(theme.line)
                        .bg(theme.surface)
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(theme.primary)
                        .child(Icon::new(IconName::Terminal).size(px(30.0))),
                )
                .child(
                    div()
                        .text_base()
                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                        .child(crate::i18n::tr("暂无打开的终端会话")),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.secondary_text())
                        .child(crate::i18n::tr("点击下方按钮新建本地终端，或通过快捷键 Cmd+T 快速创建。")),
                )
                .child(
                    action_button(
                        "empty-open-local-terminal-btn",
                        crate::i18n::tr("新建本地终端"),
                    )
                    .primary()
                    .px(px(16.0))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_new_local_tab(window, cx);
                    })),
                )
                .into_any_element(),
        };

        let (enter_easing, exit_duration, exit_easing) = {
            let motion = cx.theme().motion_tokens();
            (
                motion.easing_enter.clone(),
                motion.duration_fast,
                motion.easing_exit.clone(),
            )
        };
        let port_forward_presence =
            Presence::new("port-forward-panel-presence", self.is_port_forward_open)
                .transition(
                    Transition::new(if self.is_port_forward_open {
                        std::time::Duration::from_millis(160)
                    } else {
                        exit_duration
                    })
                    .easing(if self.is_port_forward_open {
                        enter_easing.clone()
                    } else {
                        exit_easing.clone()
                    }),
                )
                .sample(window, cx);
        let commands_presence = Presence::new("commands-panel-presence", self.is_commands_open)
            .transition(
                Transition::new(if self.is_commands_open {
                    std::time::Duration::from_millis(160)
                } else {
                    exit_duration
                })
                .easing(if self.is_commands_open {
                    enter_easing.clone()
                } else {
                    exit_easing.clone()
                }),
            )
            .sample(window, cx);
        let ai_presence = Presence::new("ai-panel-presence", self.is_ai_open)
            .transition(
                Transition::new(if self.is_ai_open {
                    std::time::Duration::from_millis(160)
                } else {
                    exit_duration
                })
                .easing(if self.is_ai_open {
                    enter_easing
                } else {
                    exit_easing
                }),
            )
            .sample(window, cx);

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.canvas)
            .text_color(theme.text)
            .overflow_hidden()
            .on_key_down(cx.listener(Self::on_key_down))
            .child(self.render_header(&theme, window, cx))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .overflow_hidden()
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .flex()
                            .child(content)
                            .children(self.render_detected_pills(&theme, cx)),
                    )
                    .when(self.is_port_forward_open, |el| {
                        el.child(self.render_port_forward_panel(&theme, true, window, cx))
                    })
                    .when(
                        !self.is_port_forward_open
                            && !self.is_commands_open
                            && !self.is_ai_open
                            && !self.history.open
                            && port_forward_presence.should_render(),
                        |el| {
                            let p = port_forward_presence.progress;
                            el.child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .bottom_0()
                                    .right(px(-12.0 * (1.0 - p)))
                                    .opacity(p)
                                    .child(self.render_port_forward_panel(&theme, false, window, cx)),
                            )
                        },
                    )
                    .when(self.history.open, |el| el.child(self.render_history_panel(&theme, cx)))
                    .when(self.is_commands_open, |el| {
                        el.child(self.render_commands_panel(&theme, true, cx))
                    })
                    .when(
                        !self.is_commands_open
                            && !self.is_port_forward_open
                            && !self.is_ai_open
                            && !self.history.open
                            && commands_presence.should_render(),
                        |el| {
                            let p = commands_presence.progress;
                            el.child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .bottom_0()
                                    .right(px(-12.0 * (1.0 - p)))
                                    .opacity(p)
                                    .child(self.render_commands_panel(&theme, false, cx)),
                            )
                        },
                    )
                    .when(self.is_ai_open, |el| {
                        el.on_drag_move(cx.listener(
                            |this, event: &DragMoveEvent<AiResize>, _, cx| {
                                let width =
                                    f32::from(event.bounds.right() - event.event.position.x);
                                this.ai_width = ai_width(width, event.bounds.size.width.into());
                                cx.notify();
                            },
                        ))
                        .child(
                            div()
                                .id("ai-resize")
                                .w(px(4.0))
                                .h_full()
                                .flex_shrink_0()
                                .bg(theme.line_soft)
                                .hover(|el| el.bg(theme.primary))
                                .cursor(CursorStyle::ResizeLeftRight)
                                .aria_label(crate::i18n::tr("调节 AI 侧栏宽度"))
                                .on_drag(AiResize, |_, _, _, cx| cx.new(|_| SplitDragPreview)),
                        )
                        .child(self.render_ai_panel(
                            ai_width(self.ai_width, available),
                            &theme,
                            true,
                            cx,
                        ))
                    })
                    .when(
                        !self.is_ai_open
                            && !self.is_port_forward_open
                            && !self.is_commands_open
                            && !self.history.open
                            && ai_presence.should_render(),
                        |el| {
                            let p = ai_presence.progress;
                            let width = ai_width(self.ai_width, available);
                            el.child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .bottom_0()
                                    .right(px(-12.0 * (1.0 - p)))
                                    .opacity(p)
                                    .border_l_1()
                                    .border_color(theme.line_soft)
                                    .child(self.render_ai_panel(width, &theme, false, cx)),
                            )
                        },
                    ),
            )
    }
}

#[cfg(test)]
mod tab_tests {
    use super::*;

    #[gpui_kit::test]
    fn production_warning_follows_profile_changes_in_an_open_split_tab(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use crate::app::{ai_settings::AiProviders, connections::ConnectionAction};
        use crate::persistence::DesktopRuntime;
        use gpui_kit::{base::Root, test::TestWindowExt};

        let dir = tempfile::tempdir().unwrap();
        let store = kun_core::ConfigStore::at(dir.path().join("config.json"));
        store
            .save_connection(Connection {
                id: "server".into(),
                name: "Server".into(),
                host: "example.invalid".into(),
                username: "operator".into(),
                ..Default::default()
            })
            .unwrap();
        cx.update(|app| {
            app.set_global(DesktopRuntime::with_config(store));
            app.set_global(AiProviders::default());
            gpui_kit::init(app);
        });
        let mut fixture = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let app = cx.new(|cx| KunTerminalApp::new(None, None, window, cx));
            let ws = cx.new(|cx| {
                let mut ws = TerminalWorkspace::new(
                    Arc::new(kun_core::InProcessBackend::new()),
                    crate::theme::ThemeMode::Light,
                    14.,
                    Default::default(),
                    app.downgrade(),
                    window,
                    cx,
                );
                // Detached transports exercise real tab rendering without starting a shell.
                for (pane, profile) in [("local", None), ("ssh", Some("server"))] {
                    let view = cx.new(|cx| {
                        TerminalView::new(
                            pane.into(),
                            pane.into(),
                            pane,
                            profile.map(str::to_owned),
                            Arc::new(DetachedTerminal),
                            crate::theme::ThemeMode::Light,
                            14.,
                            cx,
                        )
                    });
                    ws.panes.insert(pane.into(), view);
                }
                let mut layout = pane_layout("local", "local", None, "Local");
                let ssh = pane_layout("ssh", "ssh", Some("server"), "Server");
                assert!(layout.split_pane("local", SplitDirection::Horizontal, ssh));
                ws.tabs.push(TerminalTab {
                    id: "mixed".into(),
                    title: "Local".into(),
                    layout,
                    focused_pane_id: "local".into(),
                });
                ws.active_tab_id = Some("mixed".into());
                ws
            });
            fixture = Some(app);
            Root::new(ws, window, cx)
        });
        let app = fixture.unwrap();
        for enabled in [true, false] {
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    let action = ConnectionAction::SetMark(
                        "server".into(),
                        marks::Mark::Production,
                        enabled,
                    );
                    app.handle_connection_action(action, window, cx);
                });
            });
            cx.update(|window, cx| {
                window.render_frame(cx);
                assert_eq!(
                    window.find_all("prod-tab-mixed").len(),
                    usize::from(enabled)
                );
                assert_eq!(window.find_all("prod-pane-ssh").len(), usize::from(enabled));
                assert!(window.find_all("prod-pane-local").is_empty());
            });
        }
    }

    #[test]
    fn split_tabs_show_one_indicator_and_preserve_connection_alerts() {
        use TabIndicator::*;
        assert_eq!([Disconnected, Unread, Idle, Unread].into_iter().max(), Some(Unread));
        assert_eq!(Unread.max(Failed), Failed);
        assert_eq!(Connecting.max(Unread), Connecting);
        assert_eq!(Idle.accessible_label("host"), "host");
        assert_ne!(Unread.accessible_label("host"), Disconnected.accessible_label("host"));
    }

    #[test]
    fn hidden_local_panes_survive_until_first_measurement() {
        let mut tab = TerminalTab {
            id: "tab".into(),
            title: "Local".into(),
            layout: pane_layout("shell", "", None, "Local"),
            focused_pane_id: "shell".into(),
        };
        assert_eq!(tab.saved().unwrap().layout, tab.layout);
        let second = pane_layout("new", "", None, "Local");
        assert!(tab.layout.split_pane("shell", SplitDirection::Vertical, second));
        assert_eq!(tab.saved().unwrap().layout, tab.layout);
    }

    #[test]
    fn saves_only_attached_panes_while_ssh_is_connecting() {
        let mut tab = TerminalTab {
            id: "ssh".into(),
            title: "Server".into(),
            layout: pane_layout("remote", "", Some("profile"), "Server"),
            focused_pane_id: "remote".into(),
        };
        assert!(tab.saved().is_none());
        let local = pane_layout("local", "shell", None, "Local");
        assert!(
            tab.layout
                .split_pane("remote", SplitDirection::Horizontal, local.clone())
        );
        let saved = tab.saved().unwrap();
        assert_eq!(saved.layout, local);
        assert_eq!(saved.focused_pane_id, "local");

        let Some(LayoutNode::Pane { session_id, .. }) = tab.layout.pane_mut("remote") else {
            panic!("saving the layout removed the pending SSH pane");
        };
        *session_id = Some("attached".into());
        let saved = tab.saved().unwrap();
        assert_eq!(saved.layout, tab.layout);
        assert_eq!(saved.focused_pane_id, "remote");
    }

    #[test]
    fn ssh_split_keeps_the_original_session_until_the_new_pane_attaches() {
        for direction in [SplitDirection::Horizontal, SplitDirection::Vertical] {
            let original = pane_layout("first", "session-1", Some("server-a"), "Server A");
            let pending = pane_layout("second", "", Some("server-a"), "Server A");
            let mut tab = TerminalTab {
                id: "tab".into(),
                title: "Server A".into(),
                layout: original.clone(),
                focused_pane_id: "first".into(),
            };
            assert!(tab.layout.split_pane(&tab.focused_pane_id, direction, pending));
            tab.focused_pane_id = "second".into();
            let saved = tab.saved().unwrap();
            assert_eq!(saved.layout, original);
            assert_eq!(saved.focused_pane_id, "first");

            let Some(LayoutNode::Pane { session_id, .. }) = tab.layout.pane_mut("second") else {
                panic!("missing SSH split");
            };
            *session_id = Some("session-2".into());
            let mut saved = tab.saved().unwrap();
            assert_eq!(saved.focused_pane_id, "second");
            let second = pane_layout("second", "session-2", Some("server-a"), "Server A");
            assert_eq!(saved.layout.pane_mut("second").as_deref(), Some(&second));
            assert_eq!(saved.layout.close_pane("second"), (true, false));
            assert_eq!(saved.layout, original);
        }
    }
}
