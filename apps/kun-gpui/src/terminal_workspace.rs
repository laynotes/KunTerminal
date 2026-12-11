mod ai;
mod commands;
mod picker;

use std::collections::HashMap;
use std::sync::Arc;

use async_channel::Receiver;
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::menu::{ContextMenuExt, PopupMenuItem};
use gpui_kit::{
    AnyElement, App, Context, CursorStyle, DragMoveEvent, Entity, KeyDownEvent, SharedString, WeakEntity, Window, div,
    prelude::*, px,
};
use kun_core::SessionBackend;
use kun_layout::{LayoutNode, SplitDirection};
use kun_proto::{CommandState, SessionInfo};
use kun_terminal::{PtyError, PtyEvent, TerminalTransport};
use uuid::Uuid;

use crate::app::KunTerminalApp;
use crate::persistence::{SavedBounds, SavedTab, SavedWindow};
use crate::terminal_view::{TerminalSessionStatus, TerminalView};
use crate::theme::{KunTheme, ThemeMode};
use ai::Copilot;
use commands::CommandPanel;
use picker::TerminalPicker;

pub(crate) use picker::PickerStatus;

pub struct TerminalTab {
    pub id: String,
    pub title: String,
    pub layout: LayoutNode,
    pub focused_pane_id: String,
}

struct SplitDrag(String);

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
    CloseLeft,
    CloseRight,
    CloseAll,
}

pub struct TerminalWorkspace {
    backend: Arc<dyn SessionBackend>,
    tabs: Vec<TerminalTab>,
    active_tab_id: Option<String>,
    panes: HashMap<String, Entity<TerminalView>>,
    theme_mode: ThemeMode,
    font_size: f32,
    font_family: String,
    is_commands_open: bool,
    is_ai_open: bool,
    command_panel: CommandPanel,
    copilot: Copilot,
    picker: TerminalPicker,
    app: WeakEntity<KunTerminalApp>,
    on_log: Option<Box<dyn Fn(&str, &str, &mut App) + 'static>>,
}

impl TerminalWorkspace {
    pub fn new(
        backend: Arc<dyn SessionBackend>,
        theme_mode: ThemeMode,
        font_size: f32,
        custom_commands: CommandState,
        app: WeakEntity<KunTerminalApp>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            backend,
            tabs: Vec::new(),
            active_tab_id: None,
            panes: HashMap::new(),
            theme_mode,
            font_size,
            font_family: String::new(),
            is_commands_open: false,
            is_ai_open: false,
            command_panel: CommandPanel::new(custom_commands, window, cx),
            copilot: Copilot::new(window, cx),
            picker: TerminalPicker::new(app.clone(), window, cx),
            app,
            on_log: None,
        }
    }

    pub fn set_on_log(&mut self, on_log: impl Fn(&str, &str, &mut App) + 'static) {
        self.on_log = Some(Box::new(on_log));
    }

    pub fn tab_count(&self) -> usize {
        self.tabs.len()
    }

    pub fn set_theme_mode(&mut self, mode: ThemeMode, cx: &mut Context<Self>) {
        self.theme_mode = mode;
        for pane in self.panes.values() {
            pane.update(cx, |view, cx| view.set_theme_mode(mode, cx));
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
        let Some((pane_id, pane_entity)) = self.spawn_local_pane(cx) else {
            return;
        };

        let tab_num = self.tabs.len() + 1;
        let title = if tab_num == 1 {
            "Local Terminal".to_string()
        } else {
            format!("Local #{tab_num}")
        };

        self.insert_tab(pane_id, pane_entity, title, window, cx);
        self.emit_log("success", "已启动本地终端会话", cx);
    }

    pub fn open_ssh_tab(
        &mut self,
        info: SessionInfo,
        transport: Arc<dyn TerminalTransport>,
        rx: Receiver<PtyEvent>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = info.name.clone();
        let (pane_id, pane_entity) = self.spawn_pane(info, transport, rx, cx);
        self.insert_tab(pane_id, pane_entity, title, window, cx);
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
        let mut layout = LayoutNode::terminal_pane(pane_id.clone(), &pane.session_id, title.clone());
        if let LayoutNode::Pane { connection_id, .. } = &mut layout {
            *connection_id = pane.connection_id.clone();
        }
        let focus = pane.focus_handle.clone();
        self.panes.insert(pane_id.clone(), pane_entity);
        self.tabs.push(TerminalTab {
            id: tab_id.clone(),
            title,
            layout,
            focused_pane_id: pane_id,
        });
        self.active_tab_id = Some(tab_id);
        window.focus(&focus, cx);
        cx.notify();
    }

    pub fn focus_active_terminal(&self, window: &mut Window, cx: &mut Context<Self>) {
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
        let sessions = self.backend.list_sessions();
        let existing = self.tabs.iter_mut().find_map(|tab| {
            tab.layout.pane_ids().into_iter().find_map(|pane_id| {
                let pane = self.panes.get(&pane_id)?.read(cx);
                let matches = pane.status == TerminalSessionStatus::Active
                    && sessions.iter().any(|session| {
                        session.id == pane.session_id
                            && match connection_id {
                                Some(id) => session.connection_id == id,
                                None => session.mode == "local",
                            }
                    });
                if matches {
                    tab.focused_pane_id = pane_id;
                    Some((tab.id.clone(), pane.focus_handle.clone()))
                } else {
                    None
                }
            })
        });
        if let Some((tab_id, focus)) = existing {
            self.active_tab_id = Some(tab_id);
            window.focus(&focus, cx);
            cx.notify();
            true
        } else {
            false
        }
    }

    pub(crate) fn set_picker_status(
        &mut self,
        status: Option<PickerStatus>,
        cx: &mut Context<Self>,
    ) {
        self.picker.status = status;
        cx.notify();
    }

    pub(crate) fn reconnect_notice(&self, pane_id: &str, notice: &str, cx: &mut Context<Self>) {
        if let Some(pane) = self.panes.get(pane_id) {
            pane.update(cx, |view, cx| view.notice(notice, cx));
        }
    }

    pub(crate) fn reconnect_pane(
        &mut self,
        pane_id: &str,
        info: SessionInfo,
        transport: Arc<dyn TerminalTransport>,
        rx: Receiver<PtyEvent>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(pane) = self.panes.get(pane_id) else { return false };
        let view = pane.read(cx);
        if view.status != TerminalSessionStatus::Closed
            || view.connection_id.as_deref() != Some(info.connection_id.as_str())
        {
            return false;
        }
        let Some(LayoutNode::Pane { session_id, .. }) = self.tabs.iter_mut()
            .find_map(|tab| tab.layout.pane_mut(pane_id)) else { return false };
        *session_id = Some(info.id.clone());
        pane.update(cx, |view, cx| view.reconnect(info.id, transport, rx, cx));
        cx.notify();
        true
    }

    fn spawn_local_pane(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<(String, Entity<TerminalView>)> {
        let (info, transport, rx) = match self.backend.create_local_session(100, 30) {
            Ok(res) => res,
            Err(err) => {
                self.emit_log("danger", &format!("创建本地终端失败: {err}"), cx);
                return None;
            }
        };
        Some(self.spawn_pane(info, transport, rx, cx))
    }

    fn spawn_pane(
        &self,
        info: SessionInfo,
        transport: Arc<dyn TerminalTransport>,
        rx: Receiver<PtyEvent>,
        cx: &mut Context<Self>,
    ) -> (String, Entity<TerminalView>) {
        let pane_id = format!("pane-{}", Uuid::new_v4());
        let view = self.mount_pane(pane_id.clone(), info, transport, rx, cx);
        (pane_id, view)
    }

    fn mount_pane(
        &self,
        pane_id: String,
        info: SessionInfo,
        transport: Arc<dyn TerminalTransport>,
        rx: Receiver<PtyEvent>,
        cx: &mut Context<Self>,
    ) -> Entity<TerminalView> {
        let theme_mode = self.theme_mode;
        let font_size = self.font_size;
        let workspace_entity = cx.entity().downgrade();

        cx.new(|cx| {
            let mut view = TerminalView::new(
                info.id,
                pane_id,
                info.name,
                (info.mode == "ssh").then_some(info.connection_id),
                transport,
                rx,
                theme_mode,
                font_size,
                cx,
            );
            view.set_font_family(&self.font_family, cx);
            view.shell_os = info.os_type;
            view.set_on_state_change(move |session_id, cx| {
                if let Some(ws) = workspace_entity.upgrade() {
                    ws.update(cx, |ws, cx| {
                        let _ = ws.backend.close_session(session_id);
                        cx.notify();
                    });
                }
            });
            view
        })
    }

    pub(crate) fn layout(&self, id: String, bounds: SavedBounds) -> SavedWindow {
        let tabs = self.tabs.iter().map(|tab| SavedTab {
            id: tab.id.clone(), title: tab.title.clone(), layout: tab.layout.clone(),
            focused_pane_id: tab.focused_pane_id.clone(),
        }).collect();
        SavedWindow { id, bounds: Some(bounds), tabs, active: self.active_tab_id.clone() }
    }

    pub(crate) fn restore(&mut self, saved: SavedWindow, window: &mut Window, cx: &mut Context<Self>) {
        for item in saved.tabs {
            let mut tab = TerminalTab { id: item.id, title: item.title, layout: item.layout, focused_pane_id: item.focused_pane_id };
            for id in tab.layout.pane_ids() {
                let Some(LayoutNode::Pane { session_id, connection_id, title, .. }) = tab.layout.pane_mut(&id) else { continue };
                let saved_id = session_id.as_deref().unwrap_or_default();
                let session = self.backend.attach_terminal(saved_id).or_else(|err| {
                    if connection_id.is_none() { self.backend.create_local_session(100, 30) } else { Err(err) }
                });
                let (info, transport, rx) = match session {
                    Ok((info, transport, rx)) => (info, transport, rx),
                    Err(_) => {
                        let (sender, receiver) = async_channel::bounded(1);
                        let _ = sender.try_send(PtyEvent::Exit("disconnected".into()));
                        let info = SessionInfo {
                            id: saved_id.into(), name: title.clone().unwrap_or_else(|| tab.title.clone()),
                            connection_id: connection_id.clone().unwrap_or_default(),
                            mode: if connection_id.is_some() { "ssh" } else { "local" }.into(),
                            ..SessionInfo::default()
                        };
                        (info, Arc::new(DetachedTerminal) as Arc<dyn TerminalTransport>, receiver)
                    }
                };
                *session_id = Some(info.id.clone());
                let view = self.mount_pane(id.clone(), info, transport, rx, cx);
                self.panes.insert(id, view);
            }
            let panes = tab.layout.pane_ids();
            if let Some(first) = panes.first() {
                if !panes.contains(&tab.focused_pane_id) { tab.focused_pane_id = first.clone(); }
                self.tabs.push(tab);
            }
        }
        self.active_tab_id = saved.active.filter(|id| self.tabs.iter().any(|tab| &tab.id == id))
            .or_else(|| self.tabs.first().map(|tab| tab.id.clone()));
        self.focus_active_terminal(window, cx);
        cx.notify();
    }

    pub fn split_focused_pane(
        &mut self,
        direction: SplitDirection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(active_id) = self.active_tab_id.clone() else {
            return;
        };
        let Some((new_pane_id, new_pane_entity)) = self.spawn_local_pane(cx) else {
            return;
        };
        let pane = new_pane_entity.read(cx);
        let new_node =
            LayoutNode::terminal_pane(new_pane_id.clone(), &pane.session_id, "Local Split");
        let focus = pane.focus_handle.clone();
        self.panes.insert(new_pane_id.clone(), new_pane_entity);

        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == active_id) {
            if tab
                .layout
                .split_pane(&tab.focused_pane_id, direction, new_node)
            {
                tab.focused_pane_id = new_pane_id;
                window.focus(&focus, cx);
                self.emit_log(
                    "info",
                    match direction {
                        SplitDirection::Horizontal => "已水平分屏终端",
                        SplitDirection::Vertical => "已垂直分屏终端",
                    },
                    cx,
                );
            }
        }
        cx.notify();
    }

    pub fn close_pane(&mut self, pane_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pane) = self.panes.remove(pane_id) {
            let sid = pane.read(cx).session_id.clone();
            let _ = self.backend.close_session(&sid);
        }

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
                self.active_tab_id = self.tabs.get(next_idx).map(|t| t.id.clone());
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
            if let Some(pane) = self.panes.remove(&pane_id) {
                let sid = pane.read(cx).session_id.clone();
                let _ = self.backend.close_session(&sid);
            }
        }
        if self.active_tab_id.as_deref() == Some(tab_id) {
            let next_idx = pos.min(self.tabs.len().saturating_sub(1));
            self.active_tab_id = self.tabs.get(next_idx).map(|t| t.id.clone());
        }
        self.focus_active_terminal(window, cx);
        cx.notify();
    }

    fn handle_tab_action(&mut self, id: &str, action: TabAction, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.tabs.iter().position(|tab| tab.id == id) else { return };
        match action {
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
        let active_id = self.active_tab_id.as_deref()?;
        let tab = self.tabs.iter().find(|t| t.id == active_id)?;
        self.panes.get(&tab.focused_pane_id).cloned()
    }

    fn emit_log(&self, level: &str, msg: &str, cx: &mut Context<Self>) {
        if let Some(cb) = &self.on_log {
            cb(level, msg, cx);
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let ks = &event.keystroke;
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

    fn render_header(
        &self,
        theme: &KunTheme,
        window: &Window,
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
                    .scrollbar_width(px(0.0))
                    .children(self.tabs.iter().enumerate().map(|(index, tab)| {
                        let is_active = Some(tab.id.as_str()) == active_id;
                        let pane_ids = tab.layout.pane_ids();
                        let split_suffix = if pane_ids.len() > 1 {
                            format!(" [{}]", pane_ids.len())
                        } else {
                            String::new()
                        };
                        let any_closed = pane_ids.iter().any(|pid| {
                            self.panes
                                .get(pid)
                                .is_some_and(|p| p.read(cx).status == TerminalSessionStatus::Closed)
                        });
                        let tab_id_click = tab.id.clone();
                        let tab_id_close = tab.id.clone();
                        let tab_id_menu = tab.id.clone();
                        let workspace = cx.weak_entity();
                        let has_right = index + 1 < self.tabs.len();

                        div()
                            .id(SharedString::from(format!("term-tab-{}", tab.id)))
                            .h(px(36.0))
                            .px(px(12.0))
                            .max_w(px(260.0))
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .flex_shrink_0()
                            .cursor_pointer()
                            .border_r_1()
                            .border_color(theme.line)
                            .when(is_active, |el| {
                                el.bg(theme.canvas)
                                    .border_t_2()
                                    .border_color(theme.primary)
                                    .text_color(theme.text)
                            })
                            .when(!is_active, |el| {
                                el.bg(theme.surface)
                                    .text_color(theme.muted_strong)
                                    .hover(|h| h.bg(theme.surface_hover).text_color(theme.text))
                            })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.active_tab_id = Some(tab_id_click.clone());
                                this.focus_active_terminal(window, cx);
                                cx.notify();
                            }))
                            .context_menu(move |menu, _, _| {
                                let item = |label: &'static str, action, enabled: bool| {
                                    let id = tab_id_menu.clone();
                                    let workspace = workspace.clone();
                                    PopupMenuItem::new(label).disabled(!enabled).on_click(move |_, window, cx| {
                                        let _ = workspace.update(cx, |this, cx| this.handle_tab_action(&id, action, window, cx));
                                    })
                                };
                                menu.item(item(crate::i18n::tr("复制终端标签"), TabAction::Duplicate, true))
                                    .item(item(crate::i18n::tr("在新窗口打开"), TabAction::NewWindow, true))
                                    .separator()
                                    .item(item(crate::i18n::tr("关闭左侧标签"), TabAction::CloseLeft, index > 0))
                                    .item(item(crate::i18n::tr("关闭右侧标签"), TabAction::CloseRight, has_right))
                                    .item(item(crate::i18n::tr("关闭所有标签"), TabAction::CloseAll, true))
                            })
                            .child(
                                div()
                                    .id(SharedString::from(format!("term-tab-close-{}", tab.id)))
                                    .p(px(2.0))
                                    .rounded(px(4.0))
                                    .text_color(theme.muted)
                                    .hover(|h| h.bg(theme.danger_soft).text_color(theme.danger))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.close_tab(&tab_id_close, window, cx);
                                    }))
                                    .child(Icon::new(IconName::X).size(px(13.0))),
                            )
                            .when(any_closed, |el| {
                                el.child(div().size(px(6.0)).rounded_full().bg(theme.primary))
                            })
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    .truncate()
                                    .child(format!("{}{}", tab.title, split_suffix)),
                            )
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
                        el.child(header_icon_btn(
                            "split-horizontal-btn",
                            IconName::Columns2,
                            false,
                            theme,
                            cx.listener(|this, _, window, cx| {
                                this.split_focused_pane(SplitDirection::Horizontal, window, cx);
                            }),
                        ))
                        .child(header_icon_btn(
                            "split-vertical-btn",
                            IconName::Rows2,
                            false,
                            theme,
                            cx.listener(|this, _, window, cx| {
                                this.split_focused_pane(SplitDirection::Vertical, window, cx);
                            }),
                        ))
                    })
                    .child(header_icon_btn(
                        "toggle-commands-btn",
                        IconName::PanelRight,
                        self.is_commands_open,
                        theme,
                        cx.listener(|this, _, window, cx| {
                            this.is_commands_open = !this.is_commands_open;
                            if this.is_commands_open {
                                this.is_ai_open = false;
                                this.focus_command_search(window, cx);
                            } else {
                                this.focus_active_terminal(window, cx);
                            }
                            cx.notify();
                        }),
                    ))
                    .child(header_icon_btn(
                        "toggle-ai-btn",
                        IconName::Bot,
                        self.is_ai_open,
                        theme,
                        cx.listener(|this, _, window, cx| {
                            this.is_ai_open = !this.is_ai_open;
                            if this.is_ai_open {
                                this.is_commands_open = false;
                                this.refresh_ai_controls();
                                this.focus_ai_input(window, cx);
                            } else {
                                this.focus_active_terminal(window, cx);
                            }
                            cx.notify();
                        }),
                    )),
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
            LayoutNode::Pane { id, title, .. } => {
                let is_focused = id == focused_pane_id;
                let Some(pane_entity) = self.panes.get(id).cloned() else {
                    return div().flex_1().bg(theme.canvas).into_any_element();
                };
                let pane_id_focus = id.clone();
                let pane_id_close = id.clone();
                let pane_title = title.clone().unwrap_or_else(|| "Terminal".to_string());

                div()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .when(multi_pane, |el| {
                        el.border_1().border_color(if is_focused {
                            theme.primary
                        } else {
                            theme.line
                        })
                    })
                    .on_mouse_down(
                        gpui_kit::MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            if let Some(active_id) = this.active_tab_id.as_deref()
                                && let Some(tab) = this.tabs.iter_mut().find(|t| t.id == active_id)
                            {
                                tab.focused_pane_id = pane_id_focus.clone();
                                this.focus_active_terminal(window, cx);
                                cx.notify();
                            }
                        }),
                    )
                    .when(multi_pane, |el| {
                        el.child(
                            div()
                                .h(px(22.0))
                                .px(px(8.0))
                                .flex()
                                .items_center()
                                .justify_between()
                                .bg(theme.surface)
                                .border_b_1()
                                .border_color(theme.line_soft)
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(if is_focused {
                                            theme.text
                                        } else {
                                            theme.muted
                                        })
                                        .child(pane_title),
                                )
                                .child(
                                    div()
                                        .id(SharedString::from(format!("close-pane-{id}")))
                                        .p(px(2.0))
                                        .rounded(px(4.0))
                                        .cursor_pointer()
                                        .text_color(theme.muted)
                                        .hover(|h| h.bg(theme.danger_soft).text_color(theme.danger))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            cx.stop_propagation();
                                            this.close_pane(&pane_id_close, window, cx);
                                        }))
                                        .child(Icon::new(IconName::X).size(px(12.0))),
                                ),
                        )
                    })
                    .child(div().flex_1().min_w_0().min_h_0().child(pane_entity))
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
                let handle_width = px(5.0);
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
                    .child(div().id(SharedString::from(format!("divider-{id}"))).flex_shrink_0()
                        .bg(theme.line).hover(|el| el.bg(theme.primary))
                        .when(axis == SplitDirection::Horizontal, |el| el.w(handle_width).cursor(CursorStyle::ResizeLeftRight))
                        .when(axis == SplitDirection::Vertical, |el| el.h(handle_width).cursor(CursorStyle::ResizeUpDown))
                        .on_drag(SplitDrag(id.clone()), |_, _, _, cx| cx.new(|_| SplitDragPreview)))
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
    fn write(&self, _: &[u8]) -> Result<(), PtyError> { Err(PtyError::Write("会话已关闭".into())) }
    fn resize(&self, _: u16, _: u16) -> Result<(), PtyError> { Ok(()) }
    fn close(&self) {}
}

fn header_icon_btn(
    id: &'static str,
    icon: IconName,
    active: bool,
    theme: &KunTheme,
    on_click: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .size(px(28.0))
        .rounded(px(6.0))
        .border_1()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .when(active, |el| {
            el.border_color(theme.primary)
                .bg(theme.primary_soft)
                .text_color(theme.primary)
        })
        .when(!active, |el| {
            el.border_color(gpui_kit::transparent_black())
                .text_color(theme.muted_strong)
                .hover(|h| {
                    h.border_color(theme.line)
                        .bg(theme.surface_hover)
                        .text_color(theme.text)
                })
        })
        .on_click(on_click)
        .child(Icon::new(icon).size(px(15.0)))
}

impl Render for TerminalWorkspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = KunTheme::for_mode(self.theme_mode);
        let active_tab = self
            .active_tab_id
            .as_deref()
            .and_then(|id| self.tabs.iter().find(|t| t.id == id));

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.canvas)
            .text_color(theme.text)
            .overflow_hidden()
            .on_key_down(cx.listener(Self::on_key_down))
            .child(self.render_header(&theme, window, cx))
            .children(self.picker.render_status(&theme, cx))
            .child(match active_tab {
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
                            .text_color(theme.muted)
                            .child(crate::i18n::tr("点击下方按钮新建本地终端，或通过快捷键 Cmd+T 快速创建。")),
                    )
                    .child(
                        div()
                            .id("empty-open-local-terminal-btn")
                            .px(px(16.0))
                            .py(px(8.0))
                            .rounded(px(10.0))
                            .bg(theme.primary)
                            .text_color(theme.text_inverse)
                            .text_xs()
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .cursor_pointer()
                            .hover(|h| h.bg(theme.primary_hover))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_new_local_tab(window, cx);
                            }))
                            .child(crate::i18n::tr("新建本地终端")),
                    )
                    .into_any_element(),
                Some(tab) => {
                    let multi_pane = tab.layout.pane_ids().len() > 1;
                    let main_area = self.render_layout_node(
                        &tab.layout,
                        &tab.focused_pane_id,
                        multi_pane,
                        &theme,
                        cx,
                    );
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .flex_row()
                        .overflow_hidden()
                        .child(div().flex_1().min_w_0().min_h_0().flex().child(main_area))
                        .when(self.is_commands_open, |el| {
                            el.child(self.render_commands_panel(&theme, cx))
                        })
                        .when(self.is_ai_open, |el| {
                            el.child(self.render_ai_panel(&theme, cx))
                        })
                        .into_any_element()
                }
            })
    }
}
